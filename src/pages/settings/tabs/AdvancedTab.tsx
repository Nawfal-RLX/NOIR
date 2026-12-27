import { useState } from 'react';
import { Copy, RefreshCw } from 'lucide-react';
import { Button, SettingRow, useConfirm } from '@/components/ui';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { useAppInfo } from '@/hooks/queries';
import { api } from '@/services/api';
import type { LogLevel } from '@/types/api';
import { Section, NumberRow, SelectRow } from '../controls';

const LEVELS: { value: LogLevel; label: string }[] = [
  { value: 'error', label: 'Errors only' },
  { value: 'warn', label: 'Warnings and errors' },
  { value: 'info', label: 'Normal' },
  { value: 'debug', label: 'Detailed' },
  { value: 'trace', label: 'Everything' },
];

function Logs() {
  const toasts = useToasts();
  const [lines, setLines] = useState<string[] | null>(null);
  const [busy, setBusy] = useState(false);

  const load = async () => {
    setBusy(true);
    try {
      setLines(await api.logsTail(200));
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not read the log', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setBusy(false);
    }
  };

  const copy = async () => {
    try {
      await navigator.clipboard.writeText((lines ?? []).join('\n'));
      toasts.push({ title: 'Log copied', durationMs: 2500 });
    } catch {
      toasts.push({ tone: 'warning', title: 'Could not copy', body: 'Select the text and copy it by hand.', durationMs: 5000 });
    }
  };

  return (
    <div className="logs">
      <div className="sset__buttons">
        <Button icon={<RefreshCw size={15} />} busy={busy} onClick={() => void load()}>
          {lines ? 'Refresh the log' : 'Show the latest log lines'}
        </Button>
        {lines && lines.length > 0 && (
          <Button variant="ghost" icon={<Copy size={15} />} onClick={() => void copy()}>
            Copy
          </Button>
        )}
      </div>
      {lines &&
        (lines.length === 0 ? (
          <p className="muted">The log is empty.</p>
        ) : (
          <pre className="logs__text" tabIndex={0} aria-label="Latest log lines">
            {lines.join('\n')}
          </pre>
        ))}
    </div>
  );
}

export function AdvancedTab() {
  const { settings, reset } = useSettings();
  const save = useSaveSettings();
  const toasts = useToasts();
  const confirm = useConfirm();
  const { data: info } = useAppInfo();
  const p = settings.performance;

  const resetAll = async () => {
    const ok = await confirm({
      title: 'Reset every setting?',
      message: 'All settings go back to how NOIR first started. Your library, what you watched, your favorites, your folders and your TMDB credential are not touched.',
      confirmLabel: 'Reset settings',
      danger: true,
    });
    if (!ok) return;
    try {
      await reset();
      toasts.push({ tone: 'success', title: 'Settings reset' });
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not reset the settings', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    }
  };

  return (
    <>
      <Section title="Performance" description="The defaults suit most computers. Lower these on a slow drive or a slow connection.">
        <NumberRow title="Details fetched at once" value={p.metadataConcurrency} min={1} max={8} onCommit={(v) => save({ performance: { metadataConcurrency: v } })} />
        <NumberRow title="Images downloaded at once" value={p.imageConcurrency} min={1} max={12} onCommit={(v) => save({ performance: { imageConcurrency: v } })} />
        <NumberRow
          title="Wait after a file changes"
          hint="Several changes in a row are handled together."
          value={p.watcherDebounceMs}
          min={250}
          max={30000}
          unit="ms"
          onCommit={(v) => save({ performance: { watcherDebounceMs: v } })}
        />
        <NumberRow
          title="A new file must stay unchanged for"
          hint="Stops NOIR adding a file that is still being copied."
          value={p.fileStableMs}
          min={500}
          max={120000}
          unit="ms"
          onCommit={(v) => save({ performance: { fileStableMs: v } })}
        />
        <NumberRow title="Deepest folder level to read" hint="Folders inside folders, below a media folder." value={p.maxScanDepth} min={1} max={16} onCommit={(v) => save({ performance: { maxScanDepth: v } })} />
      </Section>

      <Section title="Logs" description="A record of what NOIR did, kept on this computer. It never contains your TMDB credential.">
        <SelectRow title="How much to record" value={settings.logging.level} options={LEVELS} onChange={(v) => save({ logging: { level: v } })} />
        <Logs />
      </Section>

      <Section title="Reset">
        <SettingRow title="Reset every setting" hint="Puts all settings back to how NOIR first started. Your library and what you watched stay as they are.">
          <Button variant="danger" onClick={() => void resetAll()}>
            Reset settings
          </Button>
        </SettingRow>
      </Section>

      {info && (
        <Section title="About NOIR">
          <dl className="kv sset__kv">
            <dt>Version</dt>
            <dd className="num">{info.version}</dd>
            <dt>System</dt>
            <dd>{info.platform}</dd>
            <dt>License</dt>
            <dd>MIT</dd>
          </dl>
          <h3 className="sset__sub">What leaves your computer</h3>
          <p className="muted">Only what is needed to look a title up. Never your file names, your folders, or what you watch.</p>
          <table className="ob__table sset__table">
            <thead>
              <tr>
                <th scope="col">Service</th>
                <th scope="col">What for</th>
                <th scope="col">What is sent</th>
              </tr>
            </thead>
            <tbody>
              {info.externalRequests.map((r) => (
                <tr key={r.host}>
                  <th scope="row">
                    {r.provider}
                    <span className="quiet">{r.host}</span>
                  </th>
                  <td>{r.purpose}</td>
                  <td>{r.dataSent}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </Section>
      )}
    </>
  );
}
