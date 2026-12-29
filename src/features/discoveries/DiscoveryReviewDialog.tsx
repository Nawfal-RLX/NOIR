import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { FileVideo, FolderOpen } from 'lucide-react';
import { Banner, Button, Dialog, Spinner } from '@/components/ui';
import { api } from '@/services/api';
import { categoryLabel, describeDiscovery, formatBytes, episodeLabel, plural } from '@/services/format';
import { keys } from '@/hooks/queries';
import { useToasts } from '@/app/toasts';
import { useNavigate } from 'react-router-dom';

/** "Review details" of something the watcher found: what it is, which files, then Import or Ignore. */
export function DiscoveryReviewDialog({ id, onClose }: { id: number; onClose: () => void }) {
  const toasts = useToasts();
  const navigate = useNavigate();
  const [busy, setBusy] = useState<'import' | 'ignore' | null>(null);
  const { data, isLoading } = useQuery({
    queryKey: [...keys.discoveries, 'one', id],
    queryFn: async () => (await api.discoveries('pending')).find((d) => d.id === id) ?? null,
  });

  const run = async (kind: 'import' | 'ignore') => {
    if (!data) return;
    setBusy(kind);
    try {
      if (kind === 'import') {
        const r = await api.importDiscovery(data.id);
        toasts.push({
          tone: 'success',
          title: r.created ? `Added ${data.title}` : `Updated ${data.title}`,
          body: r.episodesAdded > 0 ? plural(r.episodesAdded, 'episode') + ' added' : undefined,
          actions: r.mediaId ? [{ label: 'Open', onClick: () => navigate(`/media/${r.mediaId}`) }] : undefined,
        });
      } else {
        await api.ignoreDiscovery(data.id);
        toasts.push({ title: `Ignoring ${data.title}`, body: 'You can bring it back in Settings > Library.' });
      }
      onClose();
    } catch (e) {
      toasts.push({ tone: 'error', title: 'That did not work', body: e instanceof Error ? e.message : undefined, durationMs: 6000 });
    } finally {
      setBusy(null);
    }
  };

  const summary = data ? describeDiscovery(data) : null;

  return (
    <Dialog
      title={summary?.title ?? 'Review details'}
      size="wide"
      onClose={onClose}
      footer={
        data ? (
          <>
            <Button variant="ghost" onClick={() => run('ignore')} busy={busy === 'ignore'} disabled={busy !== null}>
              Ignore
            </Button>
            <Button variant="primary" onClick={() => run('import')} busy={busy === 'import'} disabled={busy !== null} data-autofocus>
              Import
            </Button>
          </>
        ) : (
          <Button onClick={onClose}>Close</Button>
        )
      }
    >
      {isLoading && <Spinner large label="Loading" />}
      {!isLoading && !data && (
        <Banner tone="info" title="Already dealt with">
          This item is no longer waiting for a decision.
        </Banner>
      )}
      {data && (
        <>
          <p className="muted">{summary?.body}</p>
          <dl className="kv">
            <dt>Kind</dt>
            <dd>{data.kind === 'newEpisodes' ? 'New episodes of a title already in your library' : `New ${categoryLabel(data.category).toLowerCase()}`}</dd>
            <dt>Folder</dt>
            <dd style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
              <FolderOpen size={14} aria-hidden="true" /> <code>{data.folderPath}</code>
            </dd>
            <dt>Files</dt>
            <dd>{plural(data.fileCount, 'video file')}</dd>
          </dl>
          {data.files.length > 0 && (
            <ul className="file-list" aria-label="Files found">
              {data.files.map((f) => (
                <li key={f.relPath}>
                  <FileVideo size={15} aria-hidden="true" />
                  <span className="truncate" title={f.relPath}>
                    {f.name}
                  </span>
                  {f.episode != null && <span className="badge">{episodeLabel(f.season ?? 1, f.episode)}</span>}
                  <span className="quiet num">{formatBytes(f.size)}</span>
                </li>
              ))}
            </ul>
          )}
          {data.kind === 'newMedia' && data.fileCount === 0 && (
            <Banner tone="info" title="No episodes yet">
              The folder is empty for now. You can import it anyway; episodes you add later join it automatically.
            </Banner>
          )}
        </>
      )}
    </Dialog>
  );
}
