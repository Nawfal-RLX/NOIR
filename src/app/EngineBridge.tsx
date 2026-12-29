import { useEffect, useRef } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useLocation, useNavigate } from 'react-router-dom';
import { api } from '@/services/api';
import { transport } from '@/services/transport';
import { connectivity, discord, metadataQueue, player, scans, sync } from '@/services/live';
import { describeDiscovery, plural } from '@/services/format';
import { freshestSync, summarizeRun } from '@/features/sync/syncModel';
import { createCoalescer } from '@/services/coalesce';
import { keys, refreshLibraryQueries } from '@/hooks/queries';
import type { DiscoveryEvent } from '@/types/api';
import { useSettings } from './settings';
import { useToasts } from './toasts';
import { useOverlays } from './overlays';


/**
 * Listens to the engine for as long as the window lives: keeps the live stores up to
 * date, refreshes whatever the library changes touched, and turns what the watcher
 * finds into toasts (never into a modal).
 */
export function EngineBridge() {
  const qc = useQueryClient();
  const toasts = useToasts();
  const overlays = useOverlays();
  const navigate = useNavigate();
  const location = useLocation();
  const { settings } = useSettings();

  // the handlers below outlive renders: they read the latest values through refs
  const live = useRef({ settings, toasts, overlays, navigate, playing: false });
  live.current = { settings, toasts, overlays, navigate, playing: location.pathname.startsWith('/watch') };

  useEffect(() => {
    // The engine reports every step it takes, and a scan or a metadata run takes hundreds in a second. The screen
    // is refreshed once they pause (and at the latest half a second after the first), not once per report:
    // a refresh per report made the library redraw as often as the engine could talk.
    const refreshLibrary = createCoalescer(() => refreshLibraryQueries(qc), { quietMs: 120, maxWaitMs: 500 });
    const refreshMetadataStatus = createCoalescer(() => void qc.invalidateQueries({ queryKey: keys.metadataStatus }), { quietMs: 250, maxWaitMs: 1000 });
    const invalidateLibrary = () => refreshLibrary.request();
    const buffer: DiscoveryEvent[] = [];
    let flushTimer: number | undefined;

    const showOne = (ev: DiscoveryEvent) => {
      const { settings: s, toasts: t, overlays: o, navigate: go, playing } = live.current;
      const d = ev.discovery;
      const text = describeDiscovery(d);
      const image = s.notifications.showArtwork ? d.poster : null;
      if (ev.autoImported) {
        t.push({
          key: `discovery-${d.id}`,
          tone: 'success',
          title: d.kind === 'newEpisodes' ? `Added ${plural(ev.episodesAdded || d.episodeCount, 'episode')} to ${d.title}` : `Added ${d.title} to your library`,
          image,
          durationMs: s.notifications.durationMs,
          actions: d.mediaId ? [{ label: 'Open', onClick: () => go(`/media/${d.mediaId}`) }] : undefined,
        });
        return;
      }
      t.push({
        key: `discovery-${d.id}`,
        title: text.title,
        body: text.body,
        image,
        durationMs: s.notifications.durationMs,
        actions: [
          {
            label: 'Import',
            primary: true,
            onClick: async () => {
              try {
                const r = await api.importDiscovery(d.id);
                t.push({
                  tone: 'success',
                  title: r.created ? `Added ${d.title}` : `Updated ${d.title}`,
                  body: r.episodesAdded > 0 ? `${plural(r.episodesAdded, 'episode')} added` : undefined,
                  durationMs: 3500,
                  actions: !playing && r.mediaId ? [{ label: 'Open', onClick: () => go(`/media/${r.mediaId}`) }] : undefined,
                });
              } catch (e) {
                t.push({ tone: 'error', title: `Could not import ${d.title}`, body: e instanceof Error ? e.message : undefined, durationMs: 6000 });
              }
            },
          },
          {
            label: 'Ignore',
            onClick: async () => {
              try {
                await api.ignoreDiscovery(d.id);
              } catch {
                /* the list refreshes itself */
              }
            },
          },
          // a dialog never opens over a film: while playing there is only Import / Ignore
          ...(playing ? [] : [{ label: 'Review details', onClick: () => o.reviewDiscovery(d.id) }]),
        ],
      });
    };

    const flush = () => {
      flushTimer = undefined;
      const batch = buffer.splice(0, buffer.length);
      if (batch.length === 0) return;
      const { toasts: t, settings: s, navigate: go } = live.current;
      if (batch.length > 3) {
        t.push({
          key: 'discovery-summary',
          title: `${batch.length} new items found`,
          body: 'Review them together or import everything.',
          durationMs: s.notifications.durationMs,
          actions: [
            {
              label: 'Import all',
              primary: true,
              onClick: async () => {
                const r = await api.importAllDiscoveries();
                t.push({ tone: 'success', title: `Imported ${plural(r.imported, 'item')}`, body: r.failed ? `${r.failed} could not be imported.` : undefined, durationMs: 3500 });
              },
            },
            { label: 'Review', onClick: () => go('/discoveries') },
          ],
        });
      } else {
        batch.forEach(showOne);
      }
    };

    const offs = [
      transport.on('scan-progress', (p) => {
        scans.set((all) => ({ ...all, [p.jobId]: p }));
        if (p.state !== 'running' || p.phase === 'metadata' || p.phase === 'artwork') invalidateLibrary();
      }),
      transport.on('sync-progress', (p) => {
        const was = sync.get();
        sync.set(p);
        if (p.state !== 'running') {
          invalidateLibrary();
          void qc.invalidateQueries({ queryKey: keys.syncHistory });
          // said once, when a run this window watched comes to its end
          if (was?.jobId === p.jobId && was.state === 'running') {
            live.current.toasts.push({
              key: 'sync-finished',
              tone: p.state === 'failed' ? 'error' : p.operations.some((o) => o.state === 'failed') ? 'warning' : 'success',
              title: 'Update finished',
              body: summarizeRun(p),
              durationMs: 6000,
            });
          }
        }
      }),
      transport.on('library-changed', () => invalidateLibrary()),
      transport.on('metadata-queue', (q) => {
        const was = metadataQueue.get();
        metadataQueue.set(q);
        if (was.working && !q.working) invalidateLibrary();
        refreshMetadataStatus.request();
      }),
      transport.on('connectivity', (c) => {
        const was = connectivity.get();
        connectivity.set(c);
        void qc.invalidateQueries({ queryKey: keys.appInfo });
        if (c.online && !was?.online) void qc.invalidateQueries({ queryKey: keys.discover });
      }),
      transport.on('settings-changed', (s) => qc.setQueryData(keys.settings, s)),
      transport.on('discord-status', (s) => discord.set(s)),
      transport.on('discoveries-changed', () => {
        void qc.invalidateQueries({ queryKey: keys.discoveries });
        void qc.invalidateQueries({ queryKey: keys.counts });
      }),
      transport.on('discovery', (ev) => {
        void qc.invalidateQueries({ queryKey: keys.discoveries });
        void qc.invalidateQueries({ queryKey: keys.counts });
        if (ev.autoImported) invalidateLibrary();
        if (!live.current.settings.notifications.enabled || !ev.notify) return;
        buffer.push(ev);
        flushTimer ??= window.setTimeout(flush, 700);
      }),
      transport.on('player-state', (s) => player.set(s)),
      transport.on('notice', (n) =>
        live.current.toasts.push({
          tone: n.level === 'error' ? 'error' : n.level === 'warning' ? 'warning' : 'info',
          title: n.message,
          durationMs: n.level === 'info' ? 4000 : 7000,
        }),
      ),
      // the browser lost the engine for a while: everything may have changed
      transport.onReconnect(() => void qc.invalidateQueries()),
    ];

    // what the engine already knows
    void api.connectivity().then((c) => connectivity.set(c)).catch(() => {});
    void api.discordStatus().then((s) => discord.set(s)).catch(() => {});
    void api.scanStatus().then((list) => scans.set(Object.fromEntries(list.map((p) => [p.jobId, p])))).catch(() => {});
    void api.syncStatus().then((p) => sync.set((held) => freshestSync(held, p))).catch(() => {});
    void api.metadataStatus().then((m) => metadataQueue.set({ pending: m.pending, queuedRefreshes: m.queuedRefreshes, working: false })).catch(() => {});

    return () => {
      offs.forEach((off) => off());
      refreshLibrary.cancel();
      refreshMetadataStatus.cancel();
      if (flushTimer) window.clearTimeout(flushTimer);
    };
  }, [qc]);

  return null;
}
