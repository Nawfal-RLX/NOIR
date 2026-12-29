import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import { Link, useParams, useSearchParams } from 'react-router-dom';
import { useQueryClient } from '@tanstack/react-query';
import { Check, Compass, Ellipsis, FileWarning, Heart, Play, RefreshCw, RotateCcw, Search, Wrench } from 'lucide-react';
import { Banner, Button, EmptyState, IconButton, Menu, MenuItem, Skeleton, useConfirm } from '@/components/ui';
import { SwapArtwork } from '@/components/media/SwapArtwork';
import { resumeLabel } from '@/components/media/Hero';
import { MatchPickerDialog } from '@/features/matching';
import { useToasts } from '@/app/toasts';
import { useSettings } from '@/app/settings';
import { keys, useCredentialStatus, useDetails, useEpisodes, useUnassigned } from '@/hooks/queries';
import { api } from '@/services/api';
import { retryArtworkNow } from '@/services/artHealth';
import { connectivity } from '@/services/live';
import { useStore } from '@/services/store';
import { EngineError } from '@/services/transport';
import { categoryLabel, formatBytes, formatRuntime, isEpisodic, plural, titleLength } from '@/services/format';
import type { EpisodeDto, MediaDetails } from '@/types/api';
import { EpisodeList } from './EpisodeList';
import { describeGaps, gapCount, gapGroups } from './episodeModel';
import { SeasonBar, SEASON_PANEL_ID, seasonTabId } from './SeasonBar';
import { SeasonActions } from './SeasonActions';
import { SeriesPanel } from './SeriesPanel';
import { bulkLabel, bulkScope, episodesOfSeason, formatAirDate, genresFor, heroFacts, metaFor, seasonChips, seasonName, seasonRecord, selectedSeason, sortEpisodes } from './seasonModel';
import { ArtComingSoon, EpisodeGapsNotice, MetadataNotice, RelatedShelf, UnassignedFiles } from './Panels';

const SOURCE: Record<string, string> = { tmdb: 'TMDB', anilist: 'AniList' };

/** The other names a title goes by, without repeating the one on screen. */
function otherTitles(d: MediaDetails): string[] {
  const seen = new Set([d.title.toLowerCase()]);
  const out: string[] = [];
  for (const t of [d.titleRomaji, d.originalTitle, d.titleNative, d.titleEnglish]) {
    if (t && !seen.has(t.toLowerCase())) {
      seen.add(t.toLowerCase());
      out.push(t);
    }
  }
  return out;
}

/**
 * A value of the season on show that is really the series': it says so, in words, beside the value. (A
 * value the season has of its own, and every value of the whole series, is shown as it always was.)
 */
function Origin({ inherited, what, children }: { inherited: boolean; what: string; children: ReactNode }) {
  if (!inherited) return <>{children}</>;
  return (
    <span className="origin-wrap" data-origin="series" data-what={what} title={`This season has no ${what} of its own, so this is the series’ ${what}.`}>
      {children}
      <em className="origin">series</em>
    </span>
  );
}

function Loading() {
  return (
    <div className="page" aria-busy="true" aria-label="Loading the title">
      <Skeleton height={380} style={{ borderRadius: 0 }} />
      <div className="page__pad" style={{ display: 'grid', gap: 14, paddingTop: 28 }}>
        <Skeleton height={64} />
        <Skeleton height={140} />
      </div>
    </div>
  );
}

export function DetailsPage() {
  const { id } = useParams();
  const mediaId = Number(id);
  const toasts = useToasts();
  const confirm = useConfirm();
  const qc = useQueryClient();
  const online = useStore(connectivity, (c) => c?.online ?? null);

  const details = useDetails(mediaId);
  const episodesQ = useEpisodes(mediaId);
  const unassignedQ = useUnassigned(mediaId);
  const d = details.data;
  const episodes = useMemo(() => episodesQ.data ?? [], [episodesQ.data]);

  const [picker, setPicker] = useState(false);
  /** The season whose entry is being chosen by hand. */
  const [seasonPicker, setSeasonPicker] = useState<number | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [more, setMore] = useState(false);
  // the season on show lives in the address (`?season=2`): the back button and a copied link keep it, and
  // choosing one is a replacement of the address, so it adds nothing to the history
  const [params, setParams] = useSearchParams();

  useEffect(() => {
    setMore(false);
    setPicker(false);
    setSeasonPicker(null);
  }, [mediaId]);

  const invalidate = useCallback(() => {
    for (const k of [keys.details(mediaId), keys.episodes(mediaId), keys.unassigned(mediaId), ['library'], keys.home, keys.counts]) {
      void qc.invalidateQueries({ queryKey: k });
    }
  }, [qc, mediaId]);

  const act = useCallback(
    async (name: string, fn: () => Promise<void>) => {
      setBusy(name);
      try {
        await fn();
        invalidate();
      } catch (e) {
        toasts.push({ tone: 'error', title: 'That did not work', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
      } finally {
        // only this action's own mark is taken off: another one may have started since
        setBusy((b) => (b === name ? null : b));
      }
    },
    [invalidate, toasts],
  );

  // seasons: the whole series (nothing chosen) or one of its seasons. Choosing reads what is stored; it asks no provider.
  const chips = useMemo(() => (d ? seasonChips(d.seasons, episodes) : []), [d, episodes]);
  const hasSeasons = chips.length > 1;
  const selected = hasSeasons ? selectedSeason(params.get('season'), chips) : null;
  const seasonDto = useMemo(() => {
    const chip = selected == null ? null : chips.find((c) => c.season === selected);
    return d && chip ? seasonRecord(d, chip) : null;
  }, [d, chips, selected]);
  const facts = useMemo(() => (d ? heroFacts(d, seasonDto) : null), [d, seasonDto]);
  const scopeEpisodes = useMemo(() => (selected == null ? sortEpisodes(episodes) : episodesOfSeason(episodes, selected)), [episodes, selected]);

  const select = useCallback(
    (n: number | null) =>
      setParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          if (n == null) next.delete('season');
          else next.set('season', String(n));
          return next;
        },
        { replace: true },
      ),
    [setParams],
  );
  // another season has another description: start it folded again
  useEffect(() => setMore(false), [selected]);

  // development builds only (`import.meta.env.DEV` is false in a build, and this goes with it): say which title or
  // season is on screen, so that the engine writes what it knows about it to the terminal. Nothing is shown.
  useEffect(() => {
    if (import.meta.env.DEV && d) void api.diagnosticsView(mediaId, selected).catch(() => undefined);
  }, [mediaId, selected, d]);

  const { settings, update: updateSettings } = useSettings();
  const tmdbReady = useCredentialStatus().data?.configured ?? null;
  const fallbackOn = settings.metadata.animeEpisodeFallback;
  const gaps = useMemo(() => (d?.provider === 'anilist' && !fallbackOn ? gapGroups(scopeEpisodes) : []), [d?.provider, fallbackOn, scopeEpisodes]);

  const setWatched = useCallback(
    (ep: EpisodeDto, watched: boolean) => void act('episode', () => api.setEpisodeWatched(ep.id, watched).then(() => undefined)),
    [act],
  );
  // what "mark watched" would reach in the scope on show (the whole series, or the one season)
  const bulk = useMemo(() => bulkScope(episodes, selected), [episodes, selected]);
  /**
   * Marks one scope. The season is the one the button was drawn for, taken when it is pressed and sent along:
   * a season is never worked out later, so an answer that arrives after another season was opened cannot be
   * about that one.
   */
  const markScope = useCallback(
    (season: number | null, watched: boolean) =>
      void act(`watched:${season ?? 'series'}`, () => api.setMediaWatched(mediaId, watched, season).then(() => undefined)),
    [act, mediaId],
  );

  if (!Number.isFinite(mediaId)) return <NotFound />;
  if (details.isLoading) return <Loading />;
  if (details.error instanceof EngineError && details.error.code === 'not_found') return <NotFound />;
  if (details.error || !d) {
    return (
      <div className="page page--center">
        <EmptyState icon={<FileWarning size={24} />} title="This title could not be loaded" action={<Button onClick={() => void details.refetch()}>Try again</Button>}>
          {details.error instanceof Error ? details.error.message : 'Something went wrong while reading your library.'}
        </EmptyState>
      </div>
    );
  }

  const episodic = isEpisodic(d.category);
  const resume = d.resume;
  const movieFile = !episodic ? episodes[0] : undefined;
  const alt = otherTitles(d);
  const f = facts ?? heroFacts(d, null);
  const noFiles = d.stats.local === 0;
  const aired = f.scope === 'season' ? formatAirDate(f.airDate) : null;
  const long = (f.description.value?.length ?? 0) > 300;
  const seasonBusy = busy === 'season-refresh' ? 'refresh' : busy === 'season-clear' ? 'clear' : null;
  const scopeKey = selected == null ? 'series' : `season-${selected}`;
  // with several seasons a bare episode number would not say which season it is of
  const gapsNamed = hasSeasons;
  const smalls = metaFor(d, seasonDto);

  const playReason = noFiles
    ? episodic
      ? 'No video files on your disk yet'
      : 'The video file is not on your disk'
    : 'The files are not on your disk right now';

  const refresh = () =>
    void act('refresh', async () => {
      const r = await api.refresh(mediaId);
      // a refresh the viewer asked for tries the pictures that failed again: look for them now
      retryArtworkNow();
      toasts.push({
        tone: r.partial ? 'warning' : 'success',
        title: r.updated ? 'Details refreshed' : 'Details are already up to date',
        body: r.partial ? 'Some parts could not be fetched and stay as they were.' : 'Your watch history, progress and favorites are kept.',
        durationMs: 5000,
      });
    });

  const refreshSeason = () => {
    if (selected == null) return;
    const name = seasonName(selected);
    void act('season-refresh', async () => {
      const r = await api.refreshSeason(mediaId, selected);
      retryArtworkNow();
      toasts.push({
        tone: 'success',
        title: r.updated ? `${name} refreshed` : `${name} is already up to date`,
        body: 'Only this season was asked about. The series, the other seasons and your watch history are as they were.',
        durationMs: 5000,
      });
    });
  };
  const clearSeasonMatch = () => {
    if (selected == null) return;
    const name = seasonName(selected);
    void act('season-clear', async () => {
      await api.clearSeasonMatch(mediaId, selected);
      retryArtworkNow();
      toasts.push({ title: `${name} uses automatic matching again`, body: 'Its details are looked up on their own. The other seasons are as they were.', durationMs: 5000 });
    });
  };

  return (
    <div className="page">
      <header className="dhead" data-scope={f.scope} data-season={f.season ?? undefined}>
        <div className="dhead__art" aria-hidden="true">
          {f.backdrop.value || f.poster.value ? (
            <SwapArtwork
              key={d.id}
              src={f.backdrop.value ?? f.poster.value}
              fallbacks={[f.poster.value]}
              title={d.title}
              ratio="backdrop"
              eager
              boxClassName="swap--fill"
              className={f.backdrop.value ? undefined : 'dhead__art--poster'}
            />
          ) : null}
        </div>
        <div className="dhead__shade" aria-hidden="true" />
        <div className="blinds dhead__blinds" aria-hidden="true" />

        <div className="dhead__body page__pad">
          <div className="dhead__poster" data-origin={f.poster.inherited ? 'series' : 'own'}>
            <SwapArtwork key={d.id} src={f.poster.value} title={d.title} year={f.year.value} eager />
            {f.poster.inherited && (
              <span className="origin-pill" title="This season has no poster of its own, so the series’ poster is shown.">
                Series poster
              </span>
            )}
          </div>
          <div className="dhead__text">
            <h1 className="dhead__title title-face" data-length={titleLength(d.title)}>
              {d.title}
            </h1>
            {alt.length > 0 && <p className="dhead__alt quiet">{alt.join(' / ')}</p>}
            {/* what changes with the season: it fades in over the old one, nothing else on the page moves */}
            <div className="dhead__swap swap-in" key={scopeKey}>
              {f.kicker && (
                <p className="dhead__season" aria-label="Season on show">
                  <span className="dhead__kicker">{f.kicker}</span>
                  {f.seasonTitle && <span className="dhead__seasonname title-face">{f.seasonTitle}</span>}
                </p>
              )}
              <div className="meta-row">
                {f.year.value != null && f.year.value !== 0 && (
                  <Origin inherited={f.year.inherited} what="release year">
                    <span>{f.year.value}</span>
                  </Origin>
                )}
                {aired && <span data-fact="aired">Aired {aired}</span>}
                <span>{categoryLabel(d.category)}</span>
                {smalls.format && <span>{smalls.format}</span>}
                {f.rating.value != null && (
                  <Origin inherited={f.rating.inherited} what="rating">
                    <span className="num">{f.rating.value.toFixed(1)} rating</span>
                  </Origin>
                )}
                {f.voteCount.value != null && <span className="quiet num">{f.voteCount.value.toLocaleString()} votes</span>}
                {smalls.runtimeMinutes ? <span>{formatRuntime(smalls.runtimeMinutes)}</span> : null}
                {smalls.status && <span>{smalls.status}</span>}
                {smalls.seasonLabel && <span>{smalls.seasonLabel}</span>}
              </div>
              {genresFor(d, seasonDto).length > 0 && (
                <ul className="dhead__genres" aria-label="Genres">
                  {genresFor(d, seasonDto)
                    .slice(0, 6)
                    .map((g) => (
                      <li key={g} className="badge">
                        {g}
                      </li>
                    ))}
                </ul>
              )}
              {f.scope === 'series' && d.tagline && <p className="dhead__tagline">{d.tagline}</p>}
              {f.scope === 'season' && (
                <p className="dhead__about" data-origin={f.description.inherited ? 'series' : 'season'}>
                  {f.description.value == null
                    ? `About ${f.kicker}`
                    : f.description.inherited
                      ? `About the series · ${f.kicker} has no description of its own`
                      : `About ${f.kicker}`}
                </p>
              )}
              {f.description.value ? (
                <div className="dhead__desc" data-origin={f.description.inherited ? 'series' : f.scope === 'season' ? 'season' : 'own'}>
                  <p className={more ? '' : 'clamp-3'}>{f.description.value}</p>
                  {long && (
                    <button type="button" className="linklike" aria-expanded={more} onClick={() => setMore((m) => !m)}>
                      {more ? 'Show less' : 'Read more'}
                    </button>
                  )}
                </div>
              ) : (
                <p className="dhead__desc quiet">
                  {d.metadataState === 'matched' || d.metadataState === 'manual'
                    ? f.scope === 'season'
                      ? 'Neither this season nor the series has a description at the provider.'
                      : 'The provider has no description for this title.'
                    : 'No description yet: the details of this title have not been found.'}
                </p>
              )}
            </div>

            <div className="dhead__actions">
              {resume ? (
                <Link to={`/watch/${resume.episode.episodeId}`} className="btn btn--primary btn--large">
                  <Play size={18} fill="currentColor" aria-hidden="true" />
                  {resumeLabel(resume, episodic)}
                </Link>
              ) : (
                <span className="dhead__noplay">
                  <Button variant="primary" size="large" icon={<Play size={18} />} disabled aria-describedby="noplay-reason">
                    Play
                  </Button>
                  <span id="noplay-reason" className="muted">
                    {playReason}
                  </span>
                </span>
              )}
              <IconButton
                label={d.favorite ? 'Remove from favorites' : 'Add to favorites'}
                solid
                large
                aria-pressed={d.favorite}
                disabled={busy === 'favorite'}
                onClick={() => void act('favorite', () => api.setFavorite(mediaId, !d.favorite).then(() => undefined))}
              >
                <Heart size={20} fill={d.favorite ? 'currentColor' : 'none'} />
              </IconButton>
              {episodic && bulk.offered && (
                <Button
                  size="large"
                  icon={<Check size={18} />}
                  busy={busy === `watched:${selected ?? 'series'}`}
                  disabled={busy != null && busy.startsWith('watched:')}
                  data-bulk={scopeKey}
                  onClick={() => markScope(selected, !bulk.allWatched)}
                >
                  {bulkLabel(bulk)}
                </Button>
              )}
              <Menu
                trigger={({ toggle, ref, open }) => (
                  <IconButton ref={ref} label="More actions" solid large aria-haspopup="menu" aria-expanded={open} onClick={toggle}>
                    <Ellipsis size={20} />
                  </IconButton>
                )}
              >
                {(close) => (
                  <>
                    <MenuItem
                      onClick={() => {
                        close();
                        refresh();
                      }}
                    >
                      <RefreshCw size={16} aria-hidden="true" /> Refresh details
                    </MenuItem>
                    <MenuItem
                      onClick={() => {
                        close();
                        setPicker(true);
                      }}
                    >
                      <Search size={16} aria-hidden="true" /> Change match…
                    </MenuItem>
                    <MenuItem
                      disabled={d.metadataState === 'pending' || d.metadataState === 'not_found'}
                      onClick={async () => {
                        close();
                        const ok = await confirm({
                          title: 'Reset the match?',
                          message: 'NOIR forgets which title on TMDB or AniList this folder is and looks again. Your watch history, progress and favorites stay.',
                          confirmLabel: 'Reset match',
                        });
                        if (ok) void act('reset', () => api.resetMatch(mediaId).then(() => undefined));
                      }}
                    >
                      <RotateCcw size={16} aria-hidden="true" /> Reset match
                    </MenuItem>
                    <MenuItem
                      onClick={() => {
                        close();
                        void act('repair', async () => {
                          const r = await api.repairMedia(mediaId);
                          toasts.push({ title: r.count > 0 ? `Re-linked ${plural(r.count, 'file')}` : 'File links are already correct', durationMs: 4000 });
                        });
                      }}
                    >
                      <Wrench size={16} aria-hidden="true" /> Repair file links
                    </MenuItem>
                  </>
                )}
              </Menu>
            </div>
          </div>
        </div>
      </header>

      <div className="dbody page__pad">
        {d.missingOnDisk && (
          <Banner tone="danger" title="None of its files are on your disk right now">
            NOIR never deletes anything. Reconnect the drive or put the files back and they are picked up again; until then the title stays here with its watch history.
          </Banner>
        )}

        <MetadataNotice d={d} online={online} busy={busy === 'refresh'} onPick={() => setPicker(true)} onRefresh={refresh} />

        <EpisodeGapsNotice
          count={gapCount(gaps)}
          which={describeGaps(gaps, seasonName, gapsNamed)}
          tmdbReady={tmdbReady}
          busy={busy === 'fallback'}
          onEnable={() =>
            void act('fallback', async () => {
              await updateSettings({ metadata: { animeEpisodeFallback: true } });
              const r = await api.refresh(mediaId);
              retryArtworkNow();
              toasts.push({
                tone: r.partial ? 'warning' : 'success',
                title: 'Looked the episodes up on TMDB',
                body: 'You can switch this off again in Settings, under Metadata.',
                durationMs: 6000,
              });
            })
          }
        />

        {episodic ? (
          <>
            {hasSeasons && <SeasonBar chips={chips} selected={selected} series={d.stats} onSelect={select} />}
            <div
              className="sbody"
              id={hasSeasons ? SEASON_PANEL_ID : undefined}
              role={hasSeasons ? 'tabpanel' : undefined}
              aria-labelledby={hasSeasons ? seasonTabId(selected) : undefined}
              data-scope={selected == null ? 'series' : 'season'}
              data-season={selected ?? undefined}
            >
              {selected == null && (
                <div className="sbody__top">
                  <SeriesPanel d={d} chips={chips} onOpenSeason={select} />
                </div>
              )}

              <section className="dsection" aria-labelledby="episodes-title">
                <div className="dsection__head">
                  <h2 id="episodes-title">Episodes</h2>
                  {selected != null && <span className="muted">{seasonName(selected)}</span>}
                </div>
                {episodesQ.isLoading ? (
                  <div style={{ display: 'grid', gap: 10 }} aria-busy="true" aria-label="Loading the episodes">
                    {Array.from({ length: 4 }, (_, i) => (
                      <Skeleton key={i} height={96} />
                    ))}
                  </div>
                ) : episodes.length === 0 ? (
                  <EmptyState title="No episodes yet">Episodes appear here as soon as video files are added to this title’s folder.</EmptyState>
                ) : scopeEpisodes.length === 0 ? (
                  <EmptyState title={`No episodes in ${seasonName(selected ?? 1)} yet`}>
                    The provider lists none for it and none of its files are in this title’s folder. They appear here as soon as either changes.
                  </EmptyState>
                ) : (
                  <EpisodeList key={scopeKey} episodes={scopeEpisodes} backdrop={d.backdrop} poster={d.poster} grouped={selected == null && hasSeasons} onWatched={setWatched} />
                )}
              </section>
            </div>
          </>
        ) : (
          movieFile && (
            <section className="dsection" aria-labelledby="file-title">
              <div className="dsection__head">
                <h2 id="file-title">File</h2>
              </div>
              <div className="panel panel--pad filebox">
                <dl className="kv">
                  <dt>Name</dt>
                  <dd>{movieFile.fileName ?? 'No video file on your disk'}</dd>
                  {movieFile.filePath && (
                    <>
                      <dt>Location</dt>
                      <dd>
                        <code>{movieFile.filePath}</code>
                      </dd>
                    </>
                  )}
                  {movieFile.fileSize ? (
                    <>
                      <dt>Size</dt>
                      <dd>{formatBytes(movieFile.fileSize)}</dd>
                    </>
                  ) : null}
                  <dt>Progress</dt>
                  <dd>{movieFile.progress.watched ? 'Watched' : movieFile.progress.percent > 0 ? `${Math.round(movieFile.progress.percent)}% watched` : 'Not started'}</dd>
                </dl>
                <div className="dfile__actions">
                  <Button size="small" onClick={() => setWatched(movieFile, !movieFile.progress.watched)}>
                    {movieFile.progress.watched ? 'Mark as not watched' : 'Mark as watched'}
                  </Button>
                  {!movieFile.progress.watched && movieFile.progress.percent > 0 && (
                    <Button size="small" variant="ghost" onClick={() => setWatched(movieFile, false)}>
                      Reset progress
                    </Button>
                  )}
                </div>
              </div>
            </section>
          )
        )}

        <UnassignedFiles files={unassignedQ.data ?? []} onChanged={invalidate} />
        <RelatedShelf related={d.related} />

        <section className="dsection" aria-labelledby="about-title">
          <div className="dsection__head">
            <h2 id="about-title">About this title</h2>
          </div>
          <dl className="kv about">
            <dt>Folder</dt>
            <dd>
              <code>{d.folderPath}</code>
            </dd>
            {d.studios.length > 0 && (
              <>
                <dt>Studios</dt>
                <dd>{d.studios.join(', ')}</dd>
              </>
            )}
            {/* where the details come from, in a person's words: entry numbers and the time of the last check are
                for the development log (see services/diagnostics.rs), not for this page */}
            {d.provider && d.externalId ? (
              <>
                <dt>Details from</dt>
                <dd>
                  {SOURCE[d.provider] ?? d.provider}
                  {d.metadataState === 'manual' ? ', matched by you' : ''}
                </dd>
              </>
            ) : null}
            {d.fallback && (
              <>
                <dt>Episode details</dt>
                <dd>
                  Come from {SOURCE[d.fallback.provider] ?? d.fallback.provider} (“{d.fallback.title}”), because AniList has none and you switched this on in Settings.
                </dd>
              </>
            )}
          </dl>
        </section>

        <ArtComingSoon />

        {episodic && seasonDto && selected != null && (
          <SeasonActions
            d={d}
            season={seasonDto}
            busy={seasonBusy}
            onRefresh={refreshSeason}
            onMatch={() => setSeasonPicker(selected)}
            onClearMatch={clearSeasonMatch}
          />
        )}
      </div>

      {picker && <MatchPickerDialog mediaId={mediaId} initialQuery={d.folderTitle} onClose={() => setPicker(false)} />}
      {seasonPicker != null && <MatchPickerDialog mediaId={mediaId} season={seasonPicker} initialQuery={d.title} onClose={() => setSeasonPicker(null)} />}
    </div>
  );
}

function NotFound() {
  return (
    <div className="page page--center">
      <EmptyState
        blinds
        icon={<Compass size={24} />}
        title="This title is not in your library"
        action={
          <Link to="/library" className="btn btn--primary">
            Back to the library
          </Link>
        }
      >
        It may have been removed, or the link is old.
      </EmptyState>
    </div>
  );
}
