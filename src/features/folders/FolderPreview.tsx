import { useQuery } from '@tanstack/react-query';
import { CircleCheck, FolderSearch, TriangleAlert } from 'lucide-react';
import { Banner, Skeleton } from '@/components/ui';
import { api } from '@/services/api';
import { categoryLabel, plural } from '@/services/format';

/** What NOIR would find in a folder before it is added: counts by kind, a few titles, and anything wrong. */
export function FolderPreview({ path }: { path: string | null }) {
  const q = useQuery({
    queryKey: ['folder-preview', path],
    queryFn: () => api.inspectFolder(path as string),
    enabled: Boolean(path),
    retry: false,
    staleTime: 15_000,
  });

  if (!path) {
    return (
      <aside className="fpreview fpreview--idle" aria-label="Folder preview">
        <FolderSearch size={22} aria-hidden="true" />
        <p className="muted">Choose a folder to see what NOIR finds in it.</p>
      </aside>
    );
  }
  if (q.isLoading) {
    return (
      <aside className="fpreview" aria-busy="true" aria-label="Folder preview">
        <Skeleton height={20} width="60%" />
        <Skeleton height={90} />
      </aside>
    );
  }
  if (q.isError || !q.data) {
    return (
      <aside className="fpreview" aria-label="Folder preview">
        <Banner tone="warn" title="This folder could not be checked">
          {q.error instanceof Error ? q.error.message : 'Something went wrong while looking inside it.'}
        </Banner>
      </aside>
    );
  }
  const p = q.data;
  if (p.problem) {
    return (
      <aside className="fpreview" aria-label="Folder preview">
        <Banner tone="danger" title="This folder cannot be added">
          {p.problem}
        </Banner>
      </aside>
    );
  }
  const counts: [string, number][] = [
    ['movie', p.movies],
    ['series', p.series],
    ['anime', p.anime],
    ['anime-movie', p.animeMovies],
  ];
  return (
    <aside className="fpreview" aria-label="Folder preview" aria-live="polite">
      <div className="fpreview__head">
        <CircleCheck size={18} aria-hidden="true" />
        <strong>
          {p.mediaFolders === 0 ? 'No media folders yet' : `${plural(p.mediaFolders, 'media folder')}, ${plural(p.videos, 'video file')}`}
        </strong>
      </div>
      {p.mediaFolders > 0 && (
        <ul className="fpreview__counts">
          {counts
            .filter(([, n]) => n > 0)
            .map(([cat, n]) => (
              <li key={cat}>
                <span className="num">{n}</span>
                <span className="muted">{categoryLabel(cat as never)}</span>
              </li>
            ))}
          {p.emptyFolders > 0 && (
            <li>
              <span className="num">{p.emptyFolders}</span>
              <span className="muted">without videos yet</span>
            </li>
          )}
        </ul>
      )}
      {p.sample.length > 0 && (
        <ul className="fpreview__sample" aria-label="Some of what was found">
          {p.sample.slice(0, 6).map((s) => (
            <li key={`${s.category}-${s.title}-${s.year}`}>
              <span className="truncate">
                {s.title}
                {s.year ? ` (${s.year})` : ''}
              </span>
              <span className="quiet">{categoryLabel(s.category)}</span>
            </li>
          ))}
        </ul>
      )}
      {p.warnings.length > 0 && (
        <ul className="fpreview__warnings">
          {p.warnings.map((w) => (
            <li key={w}>
              <TriangleAlert size={14} aria-hidden="true" /> {w}
            </li>
          ))}
        </ul>
      )}
      {p.hint && <p className="muted fpreview__hint">{p.hint}</p>}
    </aside>
  );
}
