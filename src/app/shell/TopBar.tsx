import { useEffect, useRef, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { ArrowLeft, ArrowRight, Keyboard, Loader, RefreshCw, WifiOff } from 'lucide-react';
import { Button, IconButton, Menu, ProgressBar } from '@/components/ui';
import { api } from '@/services/api';
import { connectivity, metadataQueue, runningScan, scans, sync } from '@/services/live';
import { useStore } from '@/services/store';
import { plural } from '@/services/format';
import { useOverlays } from '../overlays';
import { GlobalSearch } from './GlobalSearch';

const PHASE_TEXT: Record<string, string> = {
  walking: 'Looking through your folders',
  importing: 'Adding titles to your library',
  metadata: 'Fetching details',
  artwork: 'Downloading artwork',
  done: 'Finishing up',
};

/** The one place that says "something is happening": scan, synchronisation or metadata work. */
function ActivityChip() {
  const scan = useStore(scans, runningScan);
  const syncing = useStore(sync, (s) => (s?.state === 'running' ? s : null));
  const queue = useStore(metadataQueue);
  if (!scan && !syncing && !(queue.working && queue.pending > 0)) return null;

  let label: string;
  let detail: string | null = null;
  let progress: { value: number; max: number } | null = null;
  let cancel: (() => void) | null = null;
  if (scan) {
    label = PHASE_TEXT[scan.phase] ?? 'Scanning';
    detail = `${plural(scan.itemsIdentified, 'title')} found, ${plural(scan.filesDiscovered, 'video file')} seen`;
    if (scan.phase === 'metadata' && scan.metadataMatched + scan.metadataPending > 0) {
      progress = { value: scan.metadataMatched, max: scan.metadataMatched + scan.metadataPending };
    }
    cancel = () => void api.cancelScan(scan.jobId);
  } else if (syncing) {
    label = 'Updating your library';
    const done = syncing.operations.reduce((n, o) => n + o.processed, 0);
    const total = syncing.operations.reduce((n, o) => n + o.total, 0);
    detail = total > 0 ? `${done} of ${total} done` : null;
    if (total > 0) progress = { value: done, max: total };
    cancel = () => void api.cancelSync();
  } else {
    label = 'Fetching details';
    detail = `${plural(queue.pending, 'title')} waiting`;
  }

  return (
    <Menu
      trigger={({ toggle, ref, open }) => (
        <button ref={ref} type="button" className="status-chip" onClick={toggle} aria-expanded={open} aria-haspopup="menu">
          <Loader size={14} className="status-chip__spin" aria-hidden="true" />
          <span>{label}</span>
        </button>
      )}
    >
      {(close) => (
        <div style={{ padding: 12, display: 'grid', gap: 10, minWidth: 280 }}>
          <strong>{label}</strong>
          {detail && <span className="muted">{detail}</span>}
          {progress ? <ProgressBar value={progress.value} max={progress.max} label={label} /> : <ProgressBar indeterminate label={label} />}
          {cancel && (
            <Button
              size="small"
              onClick={() => {
                cancel?.();
                close();
              }}
            >
              Stop
            </Button>
          )}
        </div>
      )}
    </Menu>
  );
}

/** Shown only while the providers cannot be reached. NOIR keeps working from what it has saved. */
function ConnectivityChip() {
  const conn = useStore(connectivity);
  const [busy, setBusy] = useState(false);
  if (conn?.online !== false) return null;
  return (
    <Menu
      trigger={({ toggle, ref, open }) => (
        <button ref={ref} type="button" className="status-chip status-chip--offline" onClick={toggle} aria-expanded={open} aria-haspopup="menu">
          <WifiOff size={14} aria-hidden="true" />
          <span>Offline</span>
        </button>
      )}
    >
      {() => (
        <div style={{ padding: 12, display: 'grid', gap: 10, width: 300 }}>
          <strong>You are offline</strong>
          <span className="muted">
            Your library, saved details and artwork keep working. New details and trending titles come back when the connection does.
          </span>
          <Button
            size="small"
            icon={<RefreshCw size={14} />}
            busy={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await api.retryConnectivity();
              } finally {
                setBusy(false);
              }
            }}
          >
            Try again
          </Button>
        </div>
      )}
    </Menu>
  );
}

export function TopBar() {
  const navigate = useNavigate();
  const overlays = useOverlays();
  const searchRef = useRef<HTMLInputElement>(null);

  // "/" jumps to search, "?" lists the shortcuts
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const typing = el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);
      if (typing || e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.key === '/') {
        e.preventDefault();
        searchRef.current?.focus();
      } else if (e.key === '?') {
        e.preventDefault();
        overlays.showShortcuts();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [overlays]);

  return (
    <header className="topbar">
      <div className="topbar__nav">
        <IconButton label="Back" onClick={() => navigate(-1)}>
          <ArrowLeft size={18} />
        </IconButton>
        <IconButton label="Forward" onClick={() => navigate(1)}>
          <ArrowRight size={18} />
        </IconButton>
      </div>
      <GlobalSearch inputRef={searchRef} />
      <div className="topbar__status">
        <ActivityChip />
        <ConnectivityChip />
        <IconButton label="Keyboard shortcuts" onClick={overlays.showShortcuts}>
          <Keyboard size={18} />
        </IconButton>
      </div>
    </header>
  );
}

