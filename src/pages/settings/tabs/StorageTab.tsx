import { useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Copy } from 'lucide-react';
import { Button, IconButton, SettingRow, Skeleton, useConfirm } from '@/components/ui';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { keys, useAppInfo, useCacheStats } from '@/hooks/queries';
import { api } from '@/services/api';
import { retryArtworkNow } from '@/services/artHealth';
import { formatBytes, plural } from '@/services/format';
import { Section, SelectRow } from '../controls';
import { ARTWORK_CACHE_MB, describeArtworkFailures, describeMegabytes, withCurrent } from '../settingsModel';

type Kind = 'artwork' | 'metadata' | 'all';

const CLEAR: Record<Kind, { label: string; title: string; message: string }> = {
  artwork: {
    label: 'Clear saved artwork',
    title: 'Clear saved artwork?',
    message: 'Posters, backdrops and episode stills are deleted from this computer. NOIR downloads them again when they are needed and you are online. Until then titles show typeset cards.',
  },
  metadata: {
    label: 'Clear saved answers',
    title: 'Clear what providers answered?',
    message: 'This forgets the answers saved from TMDB and AniList. Your library keeps every detail already applied; the next refresh simply asks the providers again.',
  },
  all: {
    label: 'Clear everything saved',
    title: 'Clear all saved artwork and answers?',
    message: 'Both are cleared. Your library, what you watched and your favorites are not touched, and neither are your files.',
  },
};

function PathRow({ label, value }: { label: string; value: string }) {
  const toasts = useToasts();
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      toasts.push({ title: 'Copied', body: value, durationMs: 2500 });
    } catch {
      toasts.push({ tone: 'warning', title: 'Could not copy', body: 'Select the path and copy it by hand.', durationMs: 5000 });
    }
  };
  return (
    <SettingRow title={label}>
      <code className="path truncate" title={value}>
        {value}
      </code>
      <IconButton label={`Copy ${label.toLowerCase()}`} onClick={() => void copy()}>
        <Copy size={16} />
      </IconButton>
    </SettingRow>
  );
}

export function StorageTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const qc = useQueryClient();
  const toasts = useToasts();
  const confirm = useConfirm();
  const { data: stats, isLoading } = useCacheStats();
  const { data: info } = useAppInfo();
  const [busy, setBusy] = useState<Kind | null>(null);
  const [retrying, setRetrying] = useState(false);

  const clear = async (kind: Kind) => {
    const c = CLEAR[kind];
    const ok = await confirm({ title: c.title, message: c.message, confirmLabel: c.label, danger: true });
    if (!ok) return;
    setBusy(kind);
    try {
      qc.setQueryData(keys.cacheStats, await api.clearCache(kind));
      void qc.invalidateQueries({ queryKey: ['library'] });
      void qc.invalidateQueries({ queryKey: keys.home });
      toasts.push({ tone: 'success', title: 'Cleared' });
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not clear it', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setBusy(null);
    }
  };

  const retryFailed = async () => {
    setRetrying(true);
    try {
      qc.setQueryData(keys.cacheStats, await api.retryArtwork());
      toasts.push({ title: 'Trying again', body: 'The pictures that failed are being fetched in the background.', durationMs: 4000 });
      // the answers come in over the next moments: look again, and let the open screens pick the pictures up
      window.setTimeout(() => {
        void qc.invalidateQueries({ queryKey: keys.cacheStats });
        retryArtworkNow();
      }, 4000);
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not start', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setRetrying(false);
    }
  };

  const sizes = withCurrent(ARTWORK_CACHE_MB, settings.performance.artworkCacheMaxMb).map((mb) => ({ value: mb, label: describeMegabytes(mb) }));

  return (
    <>
      <Section title="Saved on this computer" description="Artwork and provider answers are kept so NOIR works offline and starts fast. They can always be fetched again.">
        {isLoading || !stats ? (
          <Skeleton height={48} />
        ) : (
          <dl className="stats stats--two">
            <div className="stats__item">
              <dt>Artwork</dt>
              <dd className="num">{plural(stats.artworkFiles, 'image')}</dd>
              <dd className="quiet">{formatBytes(stats.artworkBytes)}</dd>
            </div>
            <div className="stats__item">
              <dt>Provider answers</dt>
              <dd className="num">{plural(stats.metadataEntries, 'answer')}</dd>
              <dd className="quiet">{formatBytes(stats.metadataBytes)}</dd>
            </div>
          </dl>
        )}
        {stats && stats.artworkFailed > 0 && (
          <SettingRow
            title={`${plural(stats.artworkFailed, 'picture')} could not be fetched`}
            hint={`${describeArtworkFailures(stats.artworkFailures).join('. ')}. NOIR tries again by itself, a little later each time; refreshing a title tries its pictures at once.`}
          >
            <Button busy={retrying} onClick={() => void retryFailed()}>
              Try again now
            </Button>
          </SettingRow>
        )}
        <SelectRow
          title="Most artwork to keep"
          hint="When the saved artwork grows past this, the images used least recently are removed first."
          value={settings.performance.artworkCacheMaxMb}
          options={sizes}
          onChange={(v) => save({ performance: { artworkCacheMaxMb: v } })}
        />
        <div className="sset__buttons">
          {(['artwork', 'metadata', 'all'] as const).map((k) => (
            <Button key={k} variant={k === 'all' ? 'danger' : 'default'} busy={busy === k} disabled={busy !== null} onClick={() => void clear(k)}>
              {CLEAR[k].label}
            </Button>
          ))}
        </div>
      </Section>

      {info && (
        <Section title="Where things are kept" description="Everything NOIR stores lives in these folders. Your media files stay where they are.">
          <PathRow label="Library data" value={info.dataDir} />
          <PathRow label="Database" value={info.dbPath} />
          <PathRow label="Artwork" value={info.artworkDir} />
          <PathRow label="Settings" value={info.configDir} />
          <PathRow label="Logs" value={info.logsDir} />
        </Section>
      )}
    </>
  );
}
