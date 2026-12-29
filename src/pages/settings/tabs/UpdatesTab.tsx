import { useId, useMemo, useState } from 'react';
import { Check, CircleAlert, ListChecks, Minus } from 'lucide-react';
import { Button, SettingRow, Switch } from '@/components/ui';
import { RefreshDialog, SyncHistory, SyncProgressPanel, describeFields, freshestSync, isRunning, OPERATION_LABEL, planSync, refreshChoice, type PlanState } from '@/features/sync';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { useRoots } from '@/hooks/queries';
import { api } from '@/services/api';
import { plural } from '@/services/format';
import { sync } from '@/services/live';
import { useStore } from '@/services/store';
import { Section, ToggleRow } from '../controls';

const PLAN_WORD: Record<PlanState, string> = {
  'will-run': 'Will run',
  off: 'Switched off',
  'needs-titles': 'Needs titles',
  'needs-folder': 'Needs a folder',
};

export function UpdatesTab() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  const toasts = useToasts();
  const { data: roots = [] } = useRoots();
  const choice = useStore(refreshChoice);
  const running = isRunning(useStore(sync));
  const [picking, setPicking] = useState(false);
  const [starting, setStarting] = useState(false);
  const refreshId = useId();
  const noteId = useId();

  const hasFolder = roots.some((r) => r.enabled);
  const plan = useMemo(() => planSync(settings.sync, choice, hasFolder), [settings.sync, choice, hasFolder]);
  const chosen = choice.mediaIds.length;

  const confirm = async () => {
    if (!plan.request) return;
    setStarting(true);
    try {
      await api.startSync(plan.request);
      const read = await api.syncStatus();
      // progress events may have come in while the status was on its way: whichever is further on stays
      sync.set((held) => freshestSync(held, read));
    } catch (e) {
      toasts.push({ tone: 'error', title: 'The update could not start', body: e instanceof Error ? e.message : undefined, durationMs: 8000 });
    } finally {
      setStarting(false);
    }
  };

  const note = running ? 'An update is running. Let it finish, or cancel it below.' : plan.problem;

  return (
    <>
      <Section
        title="What NOIR keeps up to date"
        description="Each switch is remembered. It decides what NOIR does by itself while it watches your folders, and what the Confirm button below runs."
      >
        <ToggleRow
          title="Update New Episodes"
          hint="Detect newly added episodes for shows already in your library and update their local episode lists and counters. A new episode never creates a second copy of the show, and the number of episodes the provider lists is left as it is."
          checked={settings.sync.updateNewEpisodes}
          onChange={(v) => save({ sync: { updateNewEpisodes: v } })}
        />
        <ToggleRow
          title="Update New Shows & Movies"
          hint="Detect newly added anime, series, and movie folders, then add their metadata and artwork. A show folder with no episodes yet can still be added."
          checked={settings.sync.updateNewShows}
          onChange={(v) => save({ sync: { updateNewShows: v } })}
        />
        <SettingRow
          title="Refresh Metadata"
          htmlFor={refreshId}
          hint={
            <>
              Refresh ratings, descriptions, posters, episode information, and other available metadata for selected library items. NOIR also slowly freshens old details in the background while this is on. Your watch
              history, progress, favorites and file links are never changed.
              <span className="sset__chosen" aria-live="polite">
                {chosen === 0 ? 'No titles chosen yet.' : `${plural(chosen, 'title')} chosen: ${describeFields(choice.fields)}.`}
              </span>
            </>
          }
        >
          <Button icon={<ListChecks size={16} />} disabled={!settings.sync.refreshMetadata} onClick={() => setPicking(true)}>
            {chosen === 0 ? 'Choose titles' : 'Change titles'}
          </Button>
          <Switch id={refreshId} label="Refresh Metadata" checked={settings.sync.refreshMetadata} onChange={(v) => save({ sync: { refreshMetadata: v } })} />
        </SettingRow>
      </Section>

      <Section
        title="Run now"
        description="Confirm runs the operations that are switched on, once, one after the other. One that is switched off is skipped and says so. If one fails, the others still run."
      >
        <ul className="plan" aria-label="What Confirm will do">
          {plan.lines.map((l) => (
            <li key={l.kind} className="plan__line" data-state={l.state}>
              <span className="plan__icon" aria-hidden="true">
                {l.state === 'will-run' ? <Check size={15} strokeWidth={3} /> : l.state === 'off' ? <Minus size={15} /> : <CircleAlert size={15} />}
              </span>
              <span className="plan__text">
                <strong>{OPERATION_LABEL[l.kind]}</strong>
                <span className="muted">{l.text}</span>
              </span>
              <span className="plan__word">{PLAN_WORD[l.state]}</span>
            </li>
          ))}
        </ul>
        <div className="sset__confirm">
          <Button variant="primary" size="large" busy={starting} disabled={!plan.request || running} aria-describedby={noteId} onClick={() => void confirm()}>
            Confirm
          </Button>
          <span id={noteId} className="muted sset__note" role="status" aria-live="polite">
            {note ?? ''}
          </span>
        </div>
      </Section>

      <SyncProgressPanel />
      <SyncHistory />

      {picking && (
        <RefreshDialog
          initial={choice}
          onClose={() => setPicking(false)}
          onConfirm={(c) => {
            refreshChoice.set(c);
            setPicking(false);
          }}
        />
      )}
    </>
  );
}
