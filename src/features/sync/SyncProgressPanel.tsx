import { useState } from 'react';
import { Badge, Button, ProgressBar } from '@/components/ui';
import { useToasts } from '@/app/toasts';
import { useSyncHistory } from '@/hooks/queries';
import { api } from '@/services/api';
import { formatAgo, plural } from '@/services/format';
import { sync } from '@/services/live';
import { useStore } from '@/services/store';
import type { OperationStatus, SyncProgress } from '@/types/api';
import {
  OPERATION_LABEL,
  OPERATION_STATE_LABEL,
  isRunning,
  operationCounts,
  operationTone,
  orderedOperations,
  summarizeRun,
} from './syncModel';

function Operation({ o }: { o: OperationStatus }) {
  const active = o.state === 'running' || o.state === 'pending';
  const counts = operationCounts(o);
  return (
    <li className="sp__op" data-state={o.state}>
      <div className="sp__op-head">
        <strong>{OPERATION_LABEL[o.kind]}</strong>
        <Badge tone={operationTone(o.state)}>{OPERATION_STATE_LABEL[o.state]}</Badge>
      </div>
      {active && (
        <div className="sp__bar">
          <ProgressBar
            label={`${OPERATION_LABEL[o.kind]}, progress`}
            value={o.processed}
            max={o.total}
            indeterminate={o.state === 'pending' || o.total === 0}
          />
          {o.total > 0 && (
            <span className="quiet num">
              {o.processed} of {o.total}
            </span>
          )}
        </div>
      )}
      {counts.length > 0 && (
        <span className="meta-row meta-row--small">
          {counts.map((c) => (
            <span key={c}>{c}</span>
          ))}
        </span>
      )}
      {o.message && <p className="muted sp__message">{o.message}</p>}
      {o.errors.length > 0 && (
        <details className="sp__errors">
          <summary>{plural(o.errors.length, 'problem')}</summary>
          <ul>
            {o.errors.map((e, i) => (
              <li key={i}>{e}</li>
            ))}
          </ul>
        </details>
      )}
    </li>
  );
}

/** The run that is going now, or the one that ran last: one row per operation, each with its own state. */
export function SyncProgressPanel() {
  const toasts = useToasts();
  const progress = useStore(sync);
  const [cancelling, setCancelling] = useState(false);

  const running = isRunning(progress);
  const cancel = async () => {
    setCancelling(true);
    try {
      await api.cancelSync();
    } catch (e) {
      toasts.push({ tone: 'error', title: 'Could not stop the update', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setCancelling(false);
    }
  };

  return (
    <section className="sp panel panel--pad" aria-labelledby="sp-title">
      <div className="sp__head">
        <h3 id="sp-title">{!progress ? 'Last run' : running ? 'Running now' : 'Last run'}</h3>
        {progress && <span className="muted">{formatAgo(progress.startedAt)}</span>}
        <span className="sp__spacer" />
        {running && (
          <Button size="small" busy={cancelling} onClick={() => void cancel()}>
            Cancel
          </Button>
        )}
      </div>
      {!progress ? (
        <p className="muted">Nothing has run yet. When you press Confirm, each operation reports its own progress here.</p>
      ) : (
        <ol className="sp__ops" aria-label="Operations">
          {orderedOperations(progress).map((o) => (
            <Operation key={o.kind} o={o} />
          ))}
        </ol>
      )}
      <p className="sp__summary" role="status" aria-live="polite">
        {progress && !running ? summarizeRun(progress) : ''}
      </p>
    </section>
  );
}

function HistoryRun({ run }: { run: SyncProgress }) {
  return (
    <li>
      <details className="sp__run">
        <summary>
          <span>{formatAgo(run.startedAt)}</span>
          <span className="muted">{summarizeRun(run)}</span>
        </summary>
        <ul className="sp__run-ops">
          {orderedOperations(run).map((o) => (
            <li key={o.kind}>
              <strong>{OPERATION_LABEL[o.kind]}</strong>
              <Badge tone={operationTone(o.state)}>{OPERATION_STATE_LABEL[o.state]}</Badge>
              {o.message && <span className="muted">{o.message}</span>}
            </li>
          ))}
        </ul>
      </details>
    </li>
  );
}

/** Earlier runs, newest first, without the one shown above. */
export function SyncHistory() {
  const current = useStore(sync, (s) => s?.jobId ?? null);
  const { data = [] } = useSyncHistory();
  const earlier = data.filter((r) => r.jobId !== current && r.state !== 'running').slice(0, 5);
  if (earlier.length === 0) return null;
  return (
    <section className="sp-history" aria-labelledby="sp-history-title">
      <h3 id="sp-history-title">Earlier runs</h3>
      <ul className="sp__runs">
        {earlier.map((r) => (
          <HistoryRun key={r.jobId} run={r} />
        ))}
      </ul>
    </section>
  );
}
