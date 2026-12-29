import { useState } from 'react';
import { Link } from 'react-router-dom';
import { useQueryClient } from '@tanstack/react-query';
import { FolderPlus, RefreshCw, Trash2 } from 'lucide-react';
import { Badge, Banner, Button, EmptyState, IconButton, Skeleton, Switch, useConfirm } from '@/components/ui';
import { FolderChooserDialog } from '@/features/folders';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { keys, useIgnored, useRoots } from '@/hooks/queries';
import { api } from '@/services/api';
import { formatAgo, plural } from '@/services/format';
import { runningScan, scans } from '@/services/live';
import { useStore } from '@/services/store';
import type { RootDto } from '@/types/api';
import { Section, SelectRow, ToggleRow } from '../controls';
import { RECONCILE_MINUTES, describeMinutes, withCurrent } from '../settingsModel';

const folderName = (r: RootDto) => r.label?.trim() || r.path.split(/[\\/]/).filter(Boolean).pop() || r.path;

function RootRow({ root, scanning, onChanged }: { root: RootDto; scanning: boolean; onChanged: () => void }) {
  const toasts = useToasts();
  const confirm = useConfirm();
  const [busy, setBusy] = useState<'scan' | 'toggle' | 'remove' | null>(null);
  const name = folderName(root);

  const fail = (title: string, e: unknown) => toasts.push({ tone: 'error', title, body: e instanceof Error ? e.message : undefined, durationMs: 7000 });

  const scan = async () => {
    setBusy('scan');
    try {
      await api.startScan(root.id);
      toasts.push({ title: `Reading ${name}`, body: 'New items appear as they are found.' });
    } catch (e) {
      fail(`Could not read ${name}`, e);
    } finally {
      setBusy(null);
    }
  };

  const toggle = async (enabled: boolean) => {
    setBusy('toggle');
    try {
      await api.updateRoot(root.id, { enabled });
      onChanged();
    } catch (e) {
      fail(`Could not change ${name}`, e);
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    const ok = await confirm({
      title: `Remove ${name}?`,
      message: (
        <>
          NOIR stops listing the {plural(root.itemCount, 'title')} that came from this folder, along with what you watched in them and which you marked as favorites.
          <strong> Your files are not touched.</strong> You can add the folder again at any time.
        </>
      ),
      confirmLabel: 'Remove folder',
      danger: true,
    });
    if (!ok) return;
    setBusy('remove');
    try {
      await api.removeRoot(root.id);
      onChanged();
      toasts.push({ title: `Removed ${name}`, body: 'The files in it were left alone.' });
    } catch (e) {
      fail(`Could not remove ${name}`, e);
    } finally {
      setBusy(null);
    }
  };

  return (
    <li className="root" data-enabled={root.enabled}>
      <div className="root__text">
        <div className="root__head">
          <strong className="truncate">{name}</strong>
          {!root.available && <Badge tone="warn">Not available right now</Badge>}
          {!root.enabled && <Badge>Switched off</Badge>}
        </div>
        <code className="root__path truncate" title={root.path}>
          {root.path}
        </code>
        <span className="meta-row meta-row--small">
          <span>{plural(root.itemCount, 'title')}</span>
          <span>{root.lastSuccessfulScanAt ? `Read ${formatAgo(root.lastSuccessfulScanAt)}` : 'Not read yet'}</span>
        </span>
      </div>
      <div className="root__actions">
        <label className="root__toggle">
          <Switch label={`Include ${name} in your library`} checked={root.enabled} disabled={busy === 'toggle'} onChange={(v) => void toggle(v)} />
          <span className="muted">Included</span>
        </label>
        <Button size="small" icon={<RefreshCw size={14} />} busy={busy === 'scan'} disabled={scanning || !root.enabled || !root.available} onClick={() => void scan()}>
          Scan now
        </Button>
        <IconButton label={`Remove ${name}`} disabled={busy === 'remove' || scanning} onClick={() => void remove()}>
          <Trash2 size={16} />
        </IconButton>
      </div>
    </li>
  );
}

export function LibraryTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const qc = useQueryClient();
  const toasts = useToasts();
  const { data: roots = [], isLoading } = useRoots();
  const { data: ignored = [] } = useIgnored();
  const scanning = useStore(scans, runningScan) != null;
  const [adding, setAdding] = useState(false);

  const changed = () => {
    void qc.invalidateQueries({ queryKey: keys.roots });
    void qc.invalidateQueries({ queryKey: keys.counts });
    void qc.invalidateQueries({ queryKey: keys.appInfo });
  };

  const add = async (path: string) => {
    try {
      const r = await api.addRoot(path);
      changed();
      setAdding(false);
      toasts.push({ tone: 'success', title: `Added ${folderName(r.root)}`, body: 'NOIR is reading it now.' });
    } catch (e) {
      toasts.push({ tone: 'error', title: 'That folder could not be added', body: e instanceof Error ? e.message : undefined, durationMs: 8000 });
    }
  };

  const minutes = withCurrent(RECONCILE_MINUTES, settings.library.periodicReconcileMinutes).map((m) => ({ value: m, label: describeMinutes(m) }));

  return (
    <>
      <Section
        title="Media folders"
        description={
          <>
            Name folders <code>Title,category</code>, where the category is <code>movie</code>, <code>series</code>, <code>anime</code> or <code>anime-movie</code>. A year may follow the
            title, as in <code>Salt Road (2022),movie</code>. NOIR never changes or deletes your files.
          </>
        }
        action={
          <Button variant="primary" icon={<FolderPlus size={16} />} onClick={() => setAdding(true)}>
            Add a folder
          </Button>
        }
      >
        {isLoading ? (
          <Skeleton height={64} />
        ) : roots.length === 0 ? (
          <EmptyState icon={<FolderPlus size={22} />} title="No media folder yet" action={<Button variant="primary" onClick={() => setAdding(true)}>Choose Your Media Folder</Button>}>
            Pick the folder that holds your films, series and anime. NOIR reads it and builds your library.
          </EmptyState>
        ) : (
          <ul className="roots" aria-label="Media folders">
            {roots.map((r) => (
              <RootRow key={r.id} root={r} scanning={scanning} onChanged={changed} />
            ))}
          </ul>
        )}
        {roots.some((r) => !r.available) && (
          <Banner tone="warn" title="A folder cannot be reached">
            Its titles stay in your library and are marked as missing. Nothing is deleted. Reconnect the drive and they come back on the next scan.
          </Banner>
        )}
      </Section>

      <Section title="Keeping up with changes" description="How NOIR notices new files, and what it does about them.">
        <ToggleRow title="Check folders when NOIR starts" hint="Finds files added or moved while NOIR was closed." checked={settings.library.startupScan} onChange={(v) => save({ library: { startupScan: v } })} />
        <ToggleRow
          title="Watch folders for changes"
          hint="Notices new files as they appear. A file that is still being copied is picked up once it is finished."
          checked={settings.library.monitorFilesystem}
          onChange={(v) => save({ library: { monitorFilesystem: v } })}
        />
        <SelectRow
          title="Check everything again"
          hint="A slow sweep that catches anything the watcher missed, such as files changed on a network drive."
          value={settings.library.periodicReconcileMinutes}
          options={minutes}
          onChange={(v) => save({ library: { periodicReconcileMinutes: v } })}
        />
        <ToggleRow
          title="Add new items automatically"
          hint="Off: NOIR shows a small notice and you choose Import or Ignore. On: new items are added without asking. Which kinds it looks for is set under Updates."
          checked={settings.library.autoImport}
          onChange={(v) => save({ library: { autoImport: v } })}
        />
      </Section>

      <Section title="Ignored items" description="Things you chose not to add. They stay out of sight until you bring them back.">
        <div className="setting-row">
          <div className="setting-row__text">
            <span className="setting-row__title">{ignored.length === 0 ? 'You are not ignoring anything' : `Ignoring ${plural(ignored.length, 'item')}`}</span>
            <span className="setting-row__hint">Restore one, or all of them, on the Found in your folders page.</span>
          </div>
          <div className="setting-row__control">
            <Link className="btn" to="/discoveries">
              Open Found in your folders
            </Link>
          </div>
        </div>
      </Section>

      {adding && <FolderChooserDialog title="Add a media folder" confirmLabel="Add folder" onChoose={add} onClose={() => setAdding(false)} />}
    </>
  );
}
