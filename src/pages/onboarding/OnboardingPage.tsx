import { useEffect, useRef, useState } from 'react';
import { Navigate, useNavigate } from 'react-router-dom';
import { useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, ArrowRight, Check, FolderPlus, Trash2 } from 'lucide-react';
import { Button, ProgressBar, SettingRow, Spinner, Switch } from '@/components/ui';
import { TmdbCredential } from '@/features/credentials';
import { FolderChooser, FolderPreview } from '@/features/folders';
import { useSaveSettings, useSettings } from '@/app/settings';
import { useToasts } from '@/app/toasts';
import { useCompleteOnboarding } from '@/hooks/onboarding';
import { keys, useAppInfo, useCredentialStatus, useRoots } from '@/hooks/queries';
import { api } from '@/services/api';
import { runningScan, scans } from '@/services/live';
import { useStore } from '@/services/store';
import { plural } from '@/services/format';

const STEPS = ['Welcome', 'Media folder', 'Details', 'Preferences', 'Ready'] as const;

function Welcome() {
  const { data } = useAppInfo();
  return (
    <>
      <p className="ob__lead">
        NOIR turns the folders of films, series and anime on your computer into a cinematic library: artwork and details, what you have watched, where you stopped,
        and one click to play. Everything is played locally, and once details are fetched it all works offline.
      </p>
      <section className="ob__privacy" aria-labelledby="privacy-title">
        <h2 id="privacy-title">What leaves your computer</h2>
        <p className="muted">
          Only what is needed to look a title up. Never your file names, your folders, or what you watch.
        </p>
        {data ? (
          <table className="ob__table">
            <thead>
              <tr>
                <th scope="col">Service</th>
                <th scope="col">What for</th>
                <th scope="col">What is sent</th>
              </tr>
            </thead>
            <tbody>
              {data.externalRequests.map((r) => (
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
        ) : (
          <Spinner label="Loading" />
        )}
      </section>
    </>
  );
}

const CONVENTION: [string, string][] = [
  ['Dune (2021),movie', 'a film, with its year'],
  ['Breaking Bad,series', 'a series; Season 1, Season 2… folders inside'],
  ['Frieren,anime', 'an anime series'],
  ['Your Name,anime-movie', 'an anime film'],
];

function FolderStep() {
  const toasts = useToasts();
  const qc = useQueryClient();
  const { data: roots = [] } = useRoots();
  const [value, setValue] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const preview = useStoreFreePreview(value);

  const add = async () => {
    if (!value) return;
    setBusy(true);
    try {
      const r = await api.addRoot(value);
      await qc.invalidateQueries({ queryKey: keys.roots });
      toasts.push({ tone: 'success', title: 'Folder added', body: `${r.root.path} is being scanned.`, durationMs: 4000 });
      setValue(null);
    } catch (e) {
      toasts.push({ tone: 'error', title: 'That folder could not be added', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    } finally {
      setBusy(false);
    }
  };
  const remove = async (id: number) => {
    try {
      await api.removeRoot(id);
      await qc.invalidateQueries({ queryKey: keys.roots });
    } catch (e) {
      toasts.push({ tone: 'error', title: 'The folder could not be removed', body: e instanceof Error ? e.message : undefined });
    }
  };

  return (
    <div className="ob__folders">
      <div className="ob__chooser">
        <FolderChooser value={value} onChange={setValue} />
      </div>
      <div className="ob__side">
        <FolderPreview path={value} />
        <div className="ob__add">
          <Button variant="primary" icon={<FolderPlus size={17} />} disabled={!value || preview.blocked} busy={busy} onClick={add}>
            Add this folder
          </Button>
          {value && <span className="quiet truncate">{value}</span>}
        </div>
        {roots.length > 0 && (
          <section aria-labelledby="added-title" className="ob__added">
            <h3 id="added-title">Added so far</h3>
            <ul>
              {roots.map((r) => (
                <li key={r.id}>
                  <Check size={15} aria-hidden="true" />
                  <span className="truncate" title={r.path}>
                    {r.path}
                  </span>
                  <button type="button" className="icon-btn" aria-label={`Remove ${r.path}`} data-tip="Remove" onClick={() => void remove(r.id)}>
                    <Trash2 size={15} />
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )}
        <section className="ob__convention" aria-labelledby="convention-title">
          <h3 id="convention-title">How to name your folders</h3>
          <p className="muted">One folder per title, named with its category after the last comma. A year in brackets helps NOIR find the right one.</p>
          <ul>
            {CONVENTION.map(([name, what]) => (
              <li key={name}>
                <code>{name}</code>
                <span className="muted">{what}</span>
              </li>
            ))}
          </ul>
        </section>
      </div>
    </div>
  );
}

/** A folder with a problem (unreadable, already inside another) cannot be added. */
function useStoreFreePreview(path: string | null): { blocked: boolean } {
  const qc = useQueryClient();
  const [blocked, setBlocked] = useState(false);
  useEffect(() => {
    if (!path) return setBlocked(false);
    let live = true;
    const t = window.setTimeout(async () => {
      const p = await qc.fetchQuery({ queryKey: ['folder-preview', path], queryFn: () => api.inspectFolder(path), staleTime: 15_000 }).catch(() => null);
      if (live) setBlocked(Boolean(p?.problem));
    }, 150);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [path, qc]);
  return { blocked };
}

function DetailsStep() {
  return (
    <div className="ob__narrow">
      <p className="ob__lead">
        Anime details come from AniList, which needs nothing from you. Movies and series come from TMDB, which asks for a free key of your own. Without one NOIR still lists
        your library from the folder names; it just shows typeset title cards instead of artwork.
      </p>
      <TmdbCredential idPrefix="ob" />
      <p className="muted">You can skip this and add it later in Settings.</p>
    </div>
  );
}

function PreferencesStep() {
  const { settings } = useSettings();
  const save = useSaveSettings();
  return (
    <div className="ob__narrow">
      <p className="ob__lead">Four choices you can change at any time in Settings.</p>
      <div className="panel panel--pad">
        <SettingRow title="Add new items automatically" hint="Off: NOIR asks with a small notice when it finds something new. On: it is added without asking.">
          <Switch label="Add new items automatically" checked={settings.library.autoImport} onChange={(v) => save({ library: { autoImport: v } })} />
        </SettingRow>
        <SettingRow title="Update New Episodes" hint="New episode files of a show you already have are added to it.">
          <Switch label="Update New Episodes" checked={settings.sync.updateNewEpisodes} onChange={(v) => save({ sync: { updateNewEpisodes: v } })} />
        </SettingRow>
        <SettingRow title="Update New Shows & Movies" hint="New folders in your library are offered, or added, as new titles.">
          <Switch label="Update New Shows & Movies" checked={settings.sync.updateNewShows} onChange={(v) => save({ sync: { updateNewShows: v } })} />
        </SettingRow>
        <SettingRow title="Show notifications" hint="A small notice appears for a few seconds when something new is found. Never while a film is playing full screen.">
          <Switch label="Show notifications" checked={settings.notifications.enabled} onChange={(v) => save({ notifications: { enabled: v } })} />
        </SettingRow>
      </div>
    </div>
  );
}

function ReadyStep() {
  const scan = useStore(scans, (all) => runningScan(all) ?? Object.values(all).sort((a, b) => b.jobId - a.jobId)[0] ?? null);
  const { data: roots = [] } = useRoots();
  const credential = useCredentialStatus();
  const missingKey = credential.data?.configured === false;
  const running = scan?.state === 'running';
  return (
    <div className="ob__narrow">
      <p className="ob__lead">
        {roots.length === 0
          ? 'You did not add a folder yet. Add one any time in Settings, under Library, and your titles appear here.'
          : running
            ? 'NOIR is reading your folders. You can open the library now; the rest carries on in the background.'
            : 'Your folders have been read.'}
      </p>
      {scan && roots.length > 0 && (
        <div className="panel panel--pad ob__scan" role="status" aria-live="polite">
          <div className="ob__scan-head">
            {running && <Spinner />}
            <strong>{running ? 'Reading your folders' : 'Finished reading your folders'}</strong>
          </div>
          <dl className="ob__scan-stats">
            <div>
              <dt>Titles found</dt>
              <dd className="num">{scan.itemsIdentified}</dd>
            </div>
            <div>
              <dt>Video files</dt>
              <dd className="num">{scan.filesDiscovered}</dd>
            </div>
            <div>
              <dt>Details found</dt>
              <dd className="num">{scan.metadataMatched}</dd>
            </div>
            <div>
              <dt>Need a look</dt>
              <dd className="num">{scan.needsReview}</dd>
            </div>
          </dl>
          {running && <ProgressBar indeterminate label="Reading your folders" />}
          {!running && missingKey && (
            <p className="muted">
              Movies and series are waiting for a TMDB credential, so their details are still missing. Add one in Settings, under Metadata, and NOIR fills them in.
              Anything else that could not be matched with certainty is marked “Needs a look”.
            </p>
          )}
          {!running && !missingKey && scan.needsReview > 0 && (
            <p className="muted">{plural(scan.needsReview, 'title')} could not be matched with certainty. They are marked “Needs a look” in your library, and you choose the right one.</p>
          )}
        </div>
      )}
    </div>
  );
}

export function OnboardingPage() {
  const info = useAppInfo();
  const navigate = useNavigate();
  const complete = useCompleteOnboarding();
  const toasts = useToasts();
  const { data: roots = [] } = useRoots();
  const [step, setStep] = useState(0);
  const [finishing, setFinishing] = useState(false);
  // The engine counts a library with any folder as set up, so adding the first folder flips `onboarded`
  // while this walkthrough is still running. Only the state on arrival decides whether to leave.
  const [onArrival, setOnArrival] = useState<boolean | null>(null);
  if (onArrival === null && info.data) setOnArrival(info.data.onboarded);
  const heading = useRef<HTMLHeadingElement>(null);

  useEffect(() => {
    heading.current?.focus();
  }, [step]);

  if (onArrival) return <Navigate to="/" replace />;

  const last = step === STEPS.length - 1;
  const titles = ['Welcome to NOIR', 'Choose Your Media Folder', 'Details for your titles', 'How NOIR should behave', 'Your library is getting ready'];

  const finish = async () => {
    setFinishing(true);
    try {
      await complete();
      navigate('/', { replace: true });
    } catch (e) {
      setFinishing(false);
      toasts.push({ tone: 'error', title: 'Setup could not be finished', body: e instanceof Error ? e.message : undefined, durationMs: 7000 });
    }
  };

  return (
    <div className="ob">
      <div className="blinds ob__blinds" aria-hidden="true" />
      <header className="ob__head">
        <span className="ob__brand title-face">NOIR</span>
        <ol className="stepper" aria-label="Setup steps">
          {STEPS.map((s, i) => (
            <li key={s} className="stepper__step" aria-current={i === step ? 'step' : undefined} data-done={i < step}>
              <span className="stepper__dot" aria-hidden="true">
                {i < step ? <Check size={12} strokeWidth={3} /> : i + 1}
              </span>
              <span className="stepper__name">{s}</span>
            </li>
          ))}
        </ol>
      </header>

      <main className="ob__main">
        <h1 ref={heading} tabIndex={-1} className="ob__title title-face">
          {titles[step]}
        </h1>
        <div className="ob__content">
          {step === 0 && <Welcome />}
          {step === 1 && <FolderStep />}
          {step === 2 && <DetailsStep />}
          {step === 3 && <PreferencesStep />}
          {step === 4 && <ReadyStep />}
        </div>
      </main>

      <footer className="ob__foot">
        <Button variant="ghost" icon={<ArrowLeft size={16} />} onClick={() => setStep((s) => Math.max(0, s - 1))} disabled={step === 0 || finishing}>
          Back
        </Button>
        <span className="ob__spacer" />
        {step === 1 && roots.length === 0 && (
          <Button variant="ghost" onClick={() => setStep(2)}>
            Skip for now
          </Button>
        )}
        {step === 2 && (
          <Button variant="ghost" onClick={() => setStep(3)}>
            Skip for now
          </Button>
        )}
        {last ? (
          <Button variant="primary" size="large" busy={finishing} onClick={() => void finish()}>
            Open my library
          </Button>
        ) : (
          <Button variant="primary" size="large" onClick={() => setStep((s) => s + 1)} disabled={step === 1 && roots.length === 0}>
            Next <ArrowRight size={17} aria-hidden="true" />
          </Button>
        )}
      </footer>
    </div>
  );
}
