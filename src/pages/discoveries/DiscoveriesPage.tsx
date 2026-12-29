import { useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Eye, FolderSearch, Inbox, RefreshCw, Undo2 } from 'lucide-react';
import { Banner, Button, EmptyState, Skeleton, useConfirm } from '@/components/ui';
import { Artwork } from '@/components/media/Artwork';
import { useOverlays } from '@/app/overlays';
import { useToasts } from '@/app/toasts';
import { keys, useDiscoveries, useIgnored, useRoots } from '@/hooks/queries';
import { api } from '@/services/api';
import { runningScan, scans } from '@/services/live';
import { useStore } from '@/services/store';
import { categoryLabel, describeDiscovery, episodeSpan, formatAgo, plural } from '@/services/format';
import type { DiscoveryDto } from '@/types/api';

function Row({ d, busy, onImport, onIgnore, onReview }: { d: DiscoveryDto; busy: boolean; onImport: () => void; onIgnore: () => void; onReview: () => void }) {
  const text = describeDiscovery(d);
  const span = episodeSpan(d);
  const isNew = d.kind === 'newMedia';
  return (
    <li className="disc">
      <Artwork src={d.poster} title={d.title} year={d.year} ratio="poster" compact className="disc__art" />
      <div className="disc__text">
        <div className="disc__head">
          <strong className="disc__title">{d.title}</strong>
          <span className={`badge ${isNew ? 'badge--accent' : 'badge--new'}`}>{isNew ? `New ${categoryLabel(d.category).toLowerCase()}` : 'New episodes'}</span>
        </div>
        <p className="muted">{text.body}</p>
        <span className="meta-row meta-row--small">
          <span>{d.fileCount === 0 ? 'No video files yet' : plural(d.fileCount, 'video file')}</span>
          {span && <span>{span}</span>}
          <span>Found {formatAgo(d.createdAt)}</span>
        </span>
        <code className="disc__path truncate" title={d.folderPath}>
          {d.folderPath}
        </code>
      </div>
      <div className="disc__actions">
        <Button variant="primary" size="small" disabled={busy} onClick={onImport}>
          Import
        </Button>
        <Button size="small" disabled={busy} onClick={onIgnore}>
          Ignore
        </Button>
        <Button size="small" variant="ghost" icon={<Eye size={14} />} disabled={busy} onClick={onReview}>
          Review details
        </Button>
      </div>
    </li>
  );
}

export function DiscoveriesPage() {
  const qc = useQueryClient();
  const toasts = useToasts();
  const confirm = useConfirm();
  const overlays = useOverlays();
  const { data: pending, isLoading } = useDiscoveries();
  const { data: ignored = [] } = useIgnored();
  const { data: roots = [] } = useRoots();
  const scanning = useStore(scans, runningScan) != null;
  const [busy, setBusy] = useState<number | 'all' | null>(null);

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: keys.discoveries });
    void qc.invalidateQueries({ queryKey: keys.ignored });
    void qc.invalidateQueries({ queryKey: keys.counts });
    void qc.invalidateQueries({ queryKey: keys.home });
    void qc.invalidateQueries({ queryKey: ['library'] });
  };
  const fail = (title: string, e: unknown) =>
    toasts.push({ tone: 'error', title, body: e instanceof Error ? e.message : undefined, durationMs: 7000 });

  const doImport = async (d: DiscoveryDto) => {
    setBusy(d.id);
    try {
      const r = await api.importDiscovery(d.id);
      toasts.push({ tone: 'success', title: r.created ? `Added ${d.title}` : `Updated ${d.title}`, body: r.episodesAdded > 0 ? `${plural(r.episodesAdded, 'episode')} added` : undefined });
      refresh();
    } catch (e) {
      fail(`Could not import ${d.title}`, e);
    } finally {
      setBusy(null);
    }
  };
  const doIgnore = async (d: DiscoveryDto) => {
    setBusy(d.id);
    try {
      await api.ignoreDiscovery(d.id);
      toasts.push({ title: `Ignoring ${d.title}`, body: 'It stays ignored until it changes or you restore it below.' });
      refresh();
    } catch (e) {
      fail(`Could not ignore ${d.title}`, e);
    } finally {
      setBusy(null);
    }
  };
  const importAll = async () => {
    const ok = await confirm({
      title: `Import all ${pending?.length ?? 0} items?`,
      message: 'Every item waiting here is added to your library. Nothing on disk is changed.',
      confirmLabel: 'Import all',
    });
    if (!ok) return;
    setBusy('all');
    try {
      const r = await api.importAllDiscoveries();
      toasts.push({ tone: r.failed ? 'warning' : 'success', title: `Imported ${plural(r.imported, 'item')}`, body: r.failed ? `${r.failed} could not be imported.` : undefined });
      refresh();
    } catch (e) {
      fail('Could not import everything', e);
    } finally {
      setBusy(null);
    }
  };
  const resetIgnored = async () => {
    const ok = await confirm({
      title: 'Stop ignoring everything?',
      message: 'Ignored items are offered again the next time NOIR looks at your folders.',
      confirmLabel: 'Reset ignored items',
    });
    if (!ok) return;
    try {
      const r = await api.resetIgnored();
      toasts.push({ title: r.count > 0 ? `${plural(r.count, 'item')} will be offered again` : 'Nothing was being ignored' });
      refresh();
    } catch (e) {
      fail('Could not reset the ignored items', e);
    }
  };

  const lastScan = Math.max(0, ...roots.map((r) => r.lastSuccessfulScanAt ?? 0));
  const scanNow = async () => {
    try {
      await api.startScan();
    } catch (e) {
      fail('The scan could not start', e);
    }
  };
  const list = pending ?? [];

  return (
    <div className="page">
      <div className="page__pad disc-page">
        <header className="disc-page__head">
          <div>
            <h1 className="page-title">Found in your folders</h1>
            <p className="muted">
              {list.length > 0 ? `${plural(list.length, 'item')} waiting for you.` : 'NOIR watches your folders and tells you when something new shows up.'}
            </p>
          </div>
          <div className="disc-page__actions">
            <Button icon={<RefreshCw size={15} className={scanning ? 'status-chip__spin' : undefined} />} disabled={scanning || roots.length === 0} onClick={() => void scanNow()}>
              {scanning ? 'Scanning…' : 'Scan now'}
            </Button>
            <Button variant="primary" disabled={list.length === 0 || busy != null} busy={busy === 'all'} onClick={() => void importAll()}>
              Import all
            </Button>
          </div>
        </header>

        {isLoading ? (
          <div style={{ display: 'grid', gap: 10 }} aria-busy="true">
            {Array.from({ length: 3 }, (_, i) => (
              <Skeleton key={i} height={120} />
            ))}
          </div>
        ) : list.length === 0 ? (
          <EmptyState blinds icon={<Inbox size={24} />} title="Nothing new">
            {roots.length === 0
              ? 'Add a media folder in Settings and NOIR will tell you what it finds.'
              : `New titles and episodes you add to your folders appear here${lastScan ? `. The last full scan finished ${formatAgo(lastScan)}` : ''}.`}
          </EmptyState>
        ) : (
          <ul className="disc-list" aria-label="Waiting for your decision">
            {list.map((d) => (
              <Row key={d.id} d={d} busy={busy === d.id || busy === 'all'} onImport={() => void doImport(d)} onIgnore={() => void doIgnore(d)} onReview={() => overlays.reviewDiscovery(d.id)} />
            ))}
          </ul>
        )}

        <section className="disc-ignored" aria-labelledby="ignored-title">
          <div className="dsection__head">
            <h2 id="ignored-title">Ignored</h2>
            <span className="muted">Ignored items stay out of sight until you bring them back. A new episode you did not ignore is still offered.</span>
          </div>
          {ignored.length === 0 ? (
            <Banner tone="info">You are not ignoring anything.</Banner>
          ) : (
            <>
              <ul className="disc-ignored__list">
                {ignored.map((i) => (
                  <li key={i.id}>
                    <FolderSearch size={16} aria-hidden="true" />
                    <span className="truncate" title={i.folderPath}>
                      <strong>{i.title ?? i.folderPath}</strong>
                      <span className="quiet"> {i.fileCount === 0 ? 'whole folder' : plural(i.fileCount, 'file')}</span>
                    </span>
                    <Button
                      size="small"
                      variant="ghost"
                      icon={<Undo2 size={14} />}
                      onClick={async () => {
                        try {
                          await api.restoreIgnored(i.id);
                          refresh();
                        } catch (e) {
                          fail('Could not restore it', e);
                        }
                      }}
                    >
                      Restore
                    </Button>
                  </li>
                ))}
              </ul>
              <Button size="small" onClick={() => void resetIgnored()}>
                Reset all ignored
              </Button>
            </>
          )}
        </section>
      </div>
    </div>
  );
}
