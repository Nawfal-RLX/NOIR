import { Fragment, useMemo, useState } from 'react';
import { Link } from 'react-router-dom';
import { Check, FileWarning, Play, RotateCcw, Star } from 'lucide-react';
import { Artwork } from '@/components/media/Artwork';
import { Badge } from '@/components/ui';
import { formatClock, formatDate, formatBytes, pad2, episodeLabel } from '@/services/format';
import type { EpisodeDto } from '@/types/api';
import { episodeRating, episodeRatingTitle } from './episodeModel';
import { seasonName } from './seasonModel';

const PAGE = 60;

/** `S02E05`, `E13` for absolute numbering (it is never turned into a season), `S01E05-E06` for two-in-one files. */
export function numberLabel(ep: EpisodeDto): string {
  const base = ep.numbering === 'absolute' ? `E${pad2(ep.number)}` : episodeLabel(ep.season, ep.number);
  return ep.numberEnd != null && ep.numberEnd !== ep.number ? `${base}–E${pad2(ep.numberEnd)}` : base;
}

interface RowProps {
  ep: EpisodeDto;
  /** The show's own art, which stands in for an episode that has no picture (or whose picture cannot be had). */
  stand: readonly (string | null)[];
  glyph: 'tv' | 'film';
  onWatched: (ep: EpisodeDto, watched: boolean) => void;
}

function EpisodeRow({ ep, stand, glyph, onWatched }: RowProps) {
  const label = numberLabel(ep);
  const onDisk = ep.fileCount > 0;
  const playable = ep.available;
  const fileText = ep.fileName ? `${ep.fileName}${ep.fileSize ? `, ${formatBytes(ep.fileSize)}` : ''}` : '';
  // a file the library knew that is gone, as opposed to an episode only the provider lists
  const vanished = !onDisk && ep.missingFiles > 0;
  const partial = !ep.progress.watched && ep.progress.percent > 0;
  const title = ep.title?.trim() || `Episode ${pad2(ep.number)}`;
  const rating = episodeRating(ep);
  return (
    <li className={`ep${playable ? '' : ' ep--absent'}`} id={`ep-${ep.id}`} data-watched={ep.progress.watched ? 'true' : 'false'} data-on-disk={onDisk ? 'true' : 'false'}>
      <div className="ep__still">
        <Artwork src={ep.still} fallbacks={stand} title={label} ratio="still" compact glyph={glyph} />
        {partial && (
          <span className="poster__progress" aria-hidden="true">
            <span style={{ width: `${Math.min(100, ep.progress.percent)}%` }} />
          </span>
        )}
        {playable && (
          <Link to={`/watch/${ep.id}`} className="ep__play" aria-label={`Play ${label}, ${title}`}>
            <Play size={20} fill="currentColor" aria-hidden="true" />
          </Link>
        )}
      </div>
      <div className="ep__text">
        <div className="ep__head">
          <span className="ep__num num">{label}</span>
          <strong className="ep__title">{title}</strong>
          {ep.isNew && (
            <Badge tone="new">
              <span className="dot dot--new" aria-hidden="true" /> New
            </Badge>
          )}
          {ep.numbering === 'absolute' && (
            <span
              className="badge"
              tabIndex={0}
              data-tip="The files are numbered straight through. NOIR keeps that number and never converts it into a season."
            >
              Absolute numbering
            </span>
          )}
          {ep.numbering === 'assumed' && (
            <span className="badge" tabIndex={0} data-tip="The files do not say which season they belong to, so NOIR assumed one. You can correct it.">
              Season assumed
            </span>
          )}
          {ep.metadataSource === 'tmdb-fallback' && (
            <span className="badge" tabIndex={0} data-tip="AniList has no episode details for this title; these come from TMDB, as you chose in Settings.">
              TMDB
            </span>
          )}
          {rating != null && (
            <span className="ep__rating num" role="img" data-rating={rating} title={episodeRatingTitle(ep)} aria-label={`Rated ${rating} out of 10`}>
              <Star size={12} fill="currentColor" strokeWidth={0} aria-hidden="true" />
              {rating}
            </span>
          )}
        </div>
        <span className="meta-row meta-row--small">
          {ep.airDate && <span>{formatDate(Date.parse(ep.airDate) / 1000) || ep.airDate}</span>}
          {ep.durationSeconds != null && ep.durationSeconds > 0 && <span className="num">{formatClock(ep.durationSeconds)}</span>}
          {partial && <span className="num">{Math.round(ep.progress.percent)}% watched</span>}
          {!onDisk && !vanished && <span>Not on your disk</span>}
          {ep.progress.watched && !playable && <span className="ep__seen">Watched</span>}
          {vanished && (
            <span className="ep__missing" title={ep.missingFileName ? `It was ${ep.missingFileName}. NOIR keeps the episode until the file is back.` : undefined}>
              <FileWarning size={12} aria-hidden="true" /> File missing
            </span>
          )}
          {fileText && playable && (
            <span className="truncate ep__file" title={`${fileText}${ep.filePath ? `\n${ep.filePath}` : ''}`}>
              {fileText}
            </span>
          )}
        </span>
        {ep.description && (
          <p className="ep__desc clamp-2 muted" title={ep.description}>
            {ep.description}
          </p>
        )}
      </div>
      <div className="ep__actions">
        {partial && (
          <button
            type="button"
            className="icon-btn icon-btn--solid"
            aria-label={`Reset the progress of ${label}`}
            data-tip="Reset progress"
            onClick={() => onWatched(ep, false)}
          >
            <RotateCcw size={16} aria-hidden="true" />
          </button>
        )}
        <button
          type="button"
          className="icon-btn icon-btn--solid"
          aria-pressed={ep.progress.watched}
          aria-label={ep.progress.watched ? `Mark ${label} as not watched` : `Mark ${label} as watched`}
          data-tip={ep.progress.watched ? 'Watched' : 'Mark as watched'}
          onClick={() => onWatched(ep, !ep.progress.watched)}
        >
          <Check size={17} strokeWidth={ep.progress.watched ? 3 : 2} aria-hidden="true" />
        </button>
      </div>
    </li>
  );
}

export function EpisodeList({
  episodes,
  backdrop = null,
  poster = null,
  grouped = false,
  onWatched,
}: {
  episodes: EpisodeDto[];
  /** Artwork cache keys of the show: what stands in for an episode without a picture of its own. */
  backdrop?: string | null;
  poster?: string | null;
  /** The episodes of several seasons, in order: a heading names each season where it starts. */
  grouped?: boolean;
  onWatched: (ep: EpisodeDto, watched: boolean) => void;
}) {
  const [shown, setShown] = useState(PAGE);
  const visible = useMemo(() => episodes.slice(0, shown), [episodes, shown]);
  const stand = useMemo(() => [backdrop, poster], [backdrop, poster]);
  return (
    <>
      <ol className="eps swap-in" aria-label="Episodes">
        {visible.map((ep, i) => (
          <Fragment key={ep.id}>
            {grouped && (i === 0 || visible[i - 1]!.season !== ep.season) && (
              <li className="eps__season" aria-hidden="true" data-season={ep.season}>
                {seasonName(ep.season)}
              </li>
            )}
            <EpisodeRow ep={ep} stand={stand} glyph="tv" onWatched={onWatched} />
          </Fragment>
        ))}
      </ol>
      {episodes.length > shown && (
        <button type="button" className="btn btn--ghost eps__more" onClick={() => setShown((n) => n + PAGE)}>
          Show {Math.min(PAGE, episodes.length - shown)} more of {episodes.length - shown} left
        </button>
      )}
    </>
  );
}
