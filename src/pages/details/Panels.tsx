import { useState } from 'react';
import { Link } from 'react-router-dom';
import { FileQuestion, Images } from 'lucide-react';
import { Button, Banner } from '@/components/ui';
import { Artwork } from '@/components/media/Artwork';
import { Shelf } from '@/components/media/Shelf';
import { api } from '@/services/api';
import { formatBytes } from '@/services/format';
import type { MediaDetails, RelatedMedia, UnassignedFile } from '@/types/api';

/** What the provider said about this title and how fresh it is; the banners are for the things to do. */
export function MetadataNotice({
  d,
  online,
  busy,
  onPick,
  onRefresh,
}: {
  d: MediaDetails;
  online: boolean | null;
  busy: boolean;
  onPick: () => void;
  onRefresh: () => void;
}) {
  switch (d.metadataState) {
    case 'ambiguous':
      return (
        <Banner
          tone="warn"
          title="NOIR found several possible matches"
          action={
            <Button variant="primary" size="small" onClick={onPick}>
              Choose the right one
            </Button>
          }
        >
          It does not guess between similar titles. Pick yours and the details are filled in.
        </Banner>
      );
    case 'not_found':
      return (
        <Banner
          tone="warn"
          title="No match found"
          action={
            <Button variant="primary" size="small" onClick={onPick}>
              Search by hand
            </Button>
          }
        >
          Nothing matched “{d.folderTitle}”. The title stays in your library as it is; search under another name to add details.
        </Banner>
      );
    case 'needs_credentials':
      return (
        <Banner
          tone="info"
          title="A TMDB credential is needed for details"
          action={
            <Link to="/settings/metadata" className="btn btn--small">
              Open settings
            </Link>
          }
        >
          Movies and series are looked up with your own free TMDB key. Everything else here works without it.
        </Banner>
      );
    case 'error':
      return (
        <Banner
          tone="danger"
          title="Details could not be loaded"
          action={
            <Button size="small" busy={busy} onClick={onRefresh}>
              Try again
            </Button>
          }
        >
          {d.metadataError ?? 'The provider did not answer.'}
        </Banner>
      );
    case 'pending':
      return (
        <Banner tone="info" title={online === false ? 'Details will load when you are back online' : 'Waiting for details'}>
          {online === false ? 'You are offline. Your library and everything already saved keep working.' : 'NOIR is asking the provider. This page updates by itself.'}
        </Banner>
      );
    default:
      return null;
  }
}

/**
 * AniList lists only the episodes the streaming sites list, so some episodes on the disk have no
 * title and no picture of their own. Nothing is changed behind the viewer's back: TMDB, which usually
 * knows them, is offered, and only when the viewer says so.
 */
export function EpisodeGapsNotice({
  count,
  which,
  tmdbReady,
  busy,
  onEnable,
}: {
  /** How many episodes lack details, and which, in words (`episodes 6–10`). */
  count: number;
  which: string;
  /** Whether a TMDB credential is saved (`null` while that is being read). */
  tmdbReady: boolean | null;
  busy: boolean;
  onEnable: () => void;
}) {
  if (count === 0) return null;
  return (
    <Banner
      tone="info"
      title={`AniList has no details for ${which}`}
      action={
        tmdbReady ? (
          <Button size="small" variant="primary" busy={busy} onClick={onEnable}>
            Fill in from TMDB
          </Button>
        ) : (
          <Link to="/settings/metadata" className="btn btn--small">
            Open settings
          </Link>
        )
      }
    >
      AniList only describes the episodes the streaming sites list, so {count === 1 ? 'this one shows' : 'these show'} the artwork of the series in place of {count === 1 ? 'a picture' : 'pictures'} of {count === 1 ? 'its' : 'their'} own.{' '}
      {tmdbReady
        ? 'TMDB usually knows them. NOIR looks there only when the match is reliable, and you can switch this off again in Settings.'
        : 'TMDB usually knows them; looking there needs your own free TMDB key.'}
    </Banner>
  );
}

/** One file NOIR could not place: where it might belong, and a way to say so. */
function UnassignedRow({ file, onChanged }: { file: UnassignedFile; onChanged: () => void }) {
  const [season, setSeason] = useState(String(file.suggestedSeason ?? 1));
  const [episode, setEpisode] = useState(file.suggestedEpisode != null ? String(file.suggestedEpisode) : '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setError(e instanceof Error ? e.message : 'That did not work.');
    } finally {
      setBusy(false);
    }
  };
  const s = Number(season);
  const ep = Number(episode);
  const valid = Number.isInteger(s) && s >= 0 && s <= 200 && Number.isInteger(ep) && ep >= 1 && ep <= 9999;
  return (
    <li className="unassigned__row">
      <div className="unassigned__file">
        <strong className="truncate" title={file.relPath}>
          {file.fileName}
        </strong>
        <span className="quiet num">{formatBytes(file.size)}</span>
      </div>
      <form
        className="unassigned__form"
        onSubmit={(e) => {
          e.preventDefault();
          if (valid) void run(() => api.assignFile(file.fileId, s, ep));
        }}
      >
        <label className="unassigned__field">
          <span>Season</span>
          <input className="input" inputMode="numeric" value={season} onChange={(e) => setSeason(e.target.value)} aria-label={`Season for ${file.fileName}`} />
        </label>
        <label className="unassigned__field">
          <span>Episode</span>
          <input className="input" inputMode="numeric" value={episode} onChange={(e) => setEpisode(e.target.value)} aria-label={`Episode for ${file.fileName}`} />
        </label>
        <Button type="submit" size="small" variant="primary" disabled={!valid} busy={busy}>
          Assign
        </Button>
        <Button size="small" variant="ghost" disabled={busy} onClick={() => void run(() => api.setFileExtra(file.fileId, true))}>
          Mark as extra
        </Button>
      </form>
      {error && (
        <span className="field__error" role="alert">
          {error}
        </span>
      )}
    </li>
  );
}

export function UnassignedFiles({ files, onChanged }: { files: UnassignedFile[]; onChanged: () => void }) {
  if (files.length === 0) return null;
  return (
    <section className="dsection" aria-labelledby="unassigned-title">
      <div className="dsection__head">
        <h2 id="unassigned-title">
          <FileQuestion size={18} aria-hidden="true" /> Files NOIR could not place
        </h2>
        <span className="muted">
          {files.length === 1 ? 'This file is' : `These ${files.length} files are`} kept as they are. Tell NOIR where {files.length === 1 ? 'it belongs' : 'they belong'}, or mark
          {files.length === 1 ? ' it' : ' them'} as extras.
        </span>
      </div>
      <ul className="unassigned">
        {files.map((f) => (
          <UnassignedRow key={f.fileId} file={f} onChanged={onChanged} />
        ))}
      </ul>
    </section>
  );
}

function RelatedCard({ r }: { r: RelatedMedia }) {
  const body = (
    <>
      <div className="poster__frame">
        <Artwork src={r.poster} title={r.title} year={r.year} />
      </div>
      <div className="poster__caption">
        <strong className="truncate">{r.title}</strong>
        <span className="meta-row meta-row--small meta-row--line">
          <span>{r.relation}</span>
          {r.year && <span>{r.year}</span>}
        </span>
        {r.libraryId == null && <span className="quiet related__note">Not in your library</span>}
      </div>
    </>
  );
  return r.libraryId != null ? (
    <Link to={`/media/${r.libraryId}`} className="poster has-full" title={r.title} data-full={r.title} aria-label={`${r.title}, ${r.relation}, in your library`}>
      {body}
    </Link>
  ) : (
    <div className="poster poster--static" title={r.title} aria-label={`${r.title}, ${r.relation}, not in your library`}>
      {body}
    </div>
  );
}

export function RelatedShelf({ related }: { related: RelatedMedia[] }) {
  if (related.length === 0) return null;
  return (
    <div className="dsection">
      <Shelf title="Related" id="related">
        {related.map((r) => (
          <RelatedCard key={`${r.provider}-${r.externalId}`} r={r} />
        ))}
      </Shelf>
    </div>
  );
}

/** Every details page ends here: honest about what is not built yet. */
export function ArtComingSoon() {
  return (
    <section className="dsection art-soon" aria-labelledby="art-soon-title">
      <div className="blinds" aria-hidden="true" />
      <div className="art-soon__body">
        <Images size={22} aria-hidden="true" />
        <h2 id="art-soon-title">Art &amp; Fan Art — Coming Soon</h2>
        <p className="muted">Galleries of artwork and fan art for this title are planned. Nothing is available here yet, and NOIR shows no pictures it does not have.</p>
      </div>
    </section>
  );
}
